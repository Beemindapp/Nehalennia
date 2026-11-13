use anyhow::{Result, anyhow};
use neh_core::{Embedder, Reranker};
use ort::session::{Session, builder::GraphOptimizationLevel};
use ort::value::Tensor;
use std::path::Path;
use std::sync::Mutex;
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

const EMBED_BATCH: usize = 16;
const RERANK_BATCH: usize = 8;
const MAX_TOKENS: usize = 512;
const RERANK_MAX_TOKENS: usize = 256;

fn build_session(onnx: &Path, threads: usize) -> Result<Session> {
    let threads = threads.max(1);
    Session::builder()
        .map_err(|e| anyhow!("ort builder: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| anyhow!("ort opt level: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| anyhow!("ort intra threads: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| anyhow!("ort inter threads: {e}"))?
        .commit_from_file(onnx)
        .map_err(|e| anyhow!("load onnx {onnx:?}: {e}"))
}

fn load_tokenizer(dir: &Path, max_length: usize) -> Result<Tokenizer> {
    let mut tokenizer = Tokenizer::from_file(dir.join("tokenizer.json"))
        .map_err(|e| anyhow!("load tokenizer: {e}"))?;
    tokenizer.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::BatchLongest,
        ..Default::default()
    }));
    tokenizer
        .with_truncation(Some(TruncationParams {
            max_length: max_length.min(MAX_TOKENS),
            ..Default::default()
        }))
        .map_err(|e| anyhow!("truncation: {e}"))?;
    Ok(tokenizer)
}

fn input_names(session: &Session) -> (bool, String) {
    let has_token_type = session
        .inputs()
        .iter()
        .any(|i| i.name() == "token_type_ids");
    let output = session
        .outputs()
        .first()
        .map(|o| o.name().to_string())
        .unwrap_or_default();
    (has_token_type, output)
}

fn run(
    session: &Mutex<Session>,
    output_name: &str,
    has_token_type: bool,
    b: usize,
    s: usize,
    ids: Vec<i64>,
    mask: Vec<i64>,
) -> Result<Vec<f32>> {
    let ids_t = Tensor::from_array(([b, s], ids)).map_err(|e| anyhow!("tensor ids: {e}"))?;
    let mask_t = Tensor::from_array(([b, s], mask)).map_err(|e| anyhow!("tensor mask: {e}"))?;
    let mut session = session.lock().unwrap();
    let outputs = if has_token_type {
        let tt = Tensor::from_array(([b, s], vec![0i64; b * s]))
            .map_err(|e| anyhow!("tensor tt: {e}"))?;
        session
            .run(ort::inputs!["input_ids" => ids_t, "attention_mask" => mask_t, "token_type_ids" => tt])
            .map_err(|e| anyhow!("ort run: {e}"))?
    } else {
        session
            .run(ort::inputs!["input_ids" => ids_t, "attention_mask" => mask_t])
            .map_err(|e| anyhow!("ort run: {e}"))?
    };
    let (_shape, data) = outputs[output_name]
        .try_extract_tensor::<f32>()
        .map_err(|e| anyhow!("extract: {e}"))?;
    Ok(data.to_vec())
}

pub struct OnnxEmbedder {
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    dim: usize,
    has_token_type: bool,
    output_name: String,
}

impl OnnxEmbedder {
    pub fn open(
        model_dir: impl AsRef<Path>,
        variant: &str,
        dim: usize,
        threads: usize,
    ) -> Result<Self> {
        let dir = model_dir.as_ref();
        let file = if variant == "fp32" {
            "model.onnx"
        } else {
            "model_quantized.onnx"
        };
        let session = build_session(&dir.join("onnx").join(file), threads)?;
        let (has_token_type, output_name) = input_names(&session);
        let tokenizer = load_tokenizer(dir, MAX_TOKENS)?;
        Ok(Self {
            session: Mutex::new(session),
            tokenizer,
            dim,
            has_token_type,
            output_name,
        })
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let encs = self
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(|e| anyhow!("tokenize: {e}"))?;
        let b = encs.len();
        let s = encs.iter().map(|e| e.get_ids().len()).max().unwrap_or(0);
        if b == 0 || s == 0 {
            return Ok(vec![vec![0.0; self.dim]; b]);
        }
        let mut ids = Vec::with_capacity(b * s);
        let mut mask = Vec::with_capacity(b * s);
        for e in &encs {
            ids.extend(e.get_ids().iter().map(|&x| x as i64));
            mask.extend(e.get_attention_mask().iter().map(|&x| x as i64));
        }
        let data = run(
            &self.session,
            &self.output_name,
            self.has_token_type,
            b,
            s,
            ids,
            mask,
        )?;

        let hidden = self.dim;
        let seq = data.len() / (b * hidden);
        let mut out = Vec::with_capacity(b);
        for bi in 0..b {
            let base = bi * seq * hidden;
            let mut v = data[base..base + hidden].to_vec();
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                for x in &mut v {
                    *x /= norm;
                }
            }
            out.push(v);
        }
        Ok(out)
    }
}

impl Embedder for OnnxEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(EMBED_BATCH) {
            out.extend(self.embed_batch(batch)?);
        }
        Ok(out)
    }
}

pub struct OnnxReranker {
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    has_token_type: bool,
    output_name: String,
}

impl OnnxReranker {
    pub fn open(model_dir: impl AsRef<Path>, threads: usize) -> Result<Self> {
        let dir = model_dir.as_ref();
        let onnx_dir = dir.join("onnx");
        let onnx = ["model_int8.onnx", "model_quantized.onnx", "model.onnx"]
            .iter()
            .map(|f| onnx_dir.join(f))
            .find(|p| p.exists())
            .ok_or_else(|| anyhow!("no reranker onnx in {onnx_dir:?}"))?;
        let session = build_session(&onnx, threads)?;
        let (has_token_type, output_name) = input_names(&session);
        let tokenizer = load_tokenizer(dir, RERANK_MAX_TOKENS)?;
        Ok(Self {
            session: Mutex::new(session),
            tokenizer,
            has_token_type,
            output_name,
        })
    }

    fn score_batch(&self, pairs: Vec<(String, String)>) -> Result<Vec<f32>> {
        let b = pairs.len();
        let encs = self
            .tokenizer
            .encode_batch(pairs, true)
            .map_err(|e| anyhow!("tokenize pairs: {e}"))?;
        let s = encs.iter().map(|e| e.get_ids().len()).max().unwrap_or(0);
        if b == 0 || s == 0 {
            return Ok(vec![0.0; b]);
        }
        let mut ids = Vec::with_capacity(b * s);
        let mut mask = Vec::with_capacity(b * s);
        for e in &encs {
            ids.extend(e.get_ids().iter().map(|&x| x as i64));
            mask.extend(e.get_attention_mask().iter().map(|&x| x as i64));
        }
        let data = run(
            &self.session,
            &self.output_name,
            self.has_token_type,
            b,
            s,
            ids,
            mask,
        )?;
        let labels = (data.len() / b).max(1);
        Ok((0..b).map(|bi| data[bi * labels]).collect())
    }
}

impl Reranker for OnnxReranker {
    fn rerank(&self, query: &str, docs: &[String]) -> Result<Vec<f32>> {
        let mut out = Vec::with_capacity(docs.len());
        for batch in docs.chunks(RERANK_BATCH) {
            let pairs: Vec<(String, String)> = batch
                .iter()
                .map(|d| (query.to_string(), d.clone()))
                .collect();
            out.extend(self.score_batch(pairs)?);
        }
        Ok(out)
    }
}
