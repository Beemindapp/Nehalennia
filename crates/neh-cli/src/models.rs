use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};

struct Spec {
    repo: &'static str,
    dir: &'static str,
    files: &'static [&'static str],
}

fn registry(name: &str) -> Option<Spec> {
    match name {
        "granite-embed" => Some(Spec {
            repo: "onnx-community/granite-embedding-small-english-r2-ONNX",
            dir: "granite-embedding-small-r2",
            files: &[
                "config.json",
                "tokenizer.json",
                "tokenizer_config.json",
                "special_tokens_map.json",
                "onnx/model_quantized.onnx",
                "onnx/model_quantized.onnx_data",
            ],
        }),
        "jina-rerank" => Some(Spec {
            repo: "jinaai/jina-reranker-v2-base-multilingual",
            dir: "jina-reranker-v2",
            files: &[
                "config.json",
                "tokenizer.json",
                "tokenizer_config.json",
                "special_tokens_map.json",
                "onnx/model_int8.onnx",
            ],
        }),
        _ => None,
    }
}

pub fn known() -> &'static [&'static str] {
    &["granite-embed", "jina-rerank"]
}

pub fn pull(name: &str, models_root: &Path) -> Result<PathBuf> {
    let spec =
        registry(name).ok_or_else(|| anyhow!("unknown model '{name}'. known: {:?}", known()))?;
    let api = hf_hub::api::sync::ApiBuilder::new()
        .build()
        .map_err(|e| anyhow!("hf api: {e}"))?;
    let repo = api.model(spec.repo.to_string());
    let target = models_root.join(spec.dir);
    eprintln!("pulling {} -> {target:?}", spec.repo);
    for f in spec.files {
        eprintln!("  {f}");
        let cached = repo.get(f).map_err(|e| anyhow!("download {f}: {e}"))?;
        let dest = target.join(f);
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::copy(&cached, &dest).map_err(|e| anyhow!("copy {f}: {e}"))?;
    }
    Ok(target)
}
