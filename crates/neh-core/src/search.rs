use crate::traits::{Embedder, MetaStore, Reranker, VectorStore};
use crate::types::{ChunkRecord, SearchHit};
use anyhow::Result;
use std::collections::HashMap;

fn hit(r: ChunkRecord, score: f32) -> SearchHit {
    SearchHit {
        path: r.path,
        start_line: r.start_line,
        end_line: r.end_line,
        symbol: r.symbol,
        lang: r.lang,
        usecase: r.usecase,
        score,
        file_hash: r.file_hash,
        stale: false,
    }
}

pub fn search_vector(
    query: &str,
    k: usize,
    embedder: &dyn Embedder,
    vstore: &dyn VectorStore,
    mstore: &dyn MetaStore,
) -> Result<Vec<SearchHit>> {
    if k == 0 || vstore.is_empty() {
        return Ok(Vec::new());
    }
    let qv = embedder.embed(&[query.to_string()])?;
    let matches = vstore.search(&qv[0], k)?;
    let ids: Vec<u64> = matches.iter().map(|(id, _)| *id).collect();
    let dist: HashMap<u64, f32> = matches.into_iter().collect();

    let mut hits: Vec<SearchHit> = mstore
        .get_by_ids(&ids)?
        .into_iter()
        .map(|r| {
            let score = 1.0 - dist.get(&r.chunk_id).copied().unwrap_or(1.0);
            hit(r, score)
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(hits)
}

pub struct Retrieval<'a> {
    pub embedder: &'a dyn Embedder,
    pub reranker: Option<&'a dyn Reranker>,
    pub vstore: &'a dyn VectorStore,
    pub mstore: &'a dyn MetaStore,
}

const RRF_K: f32 = 60.0;
const RERANK_CAP: usize = 16;

pub fn search_hybrid(
    r: &Retrieval,
    query: &str,
    k: usize,
    usecase: Option<&str>,
) -> Result<Vec<SearchHit>> {
    if k == 0 {
        return Ok(Vec::new());
    }
    let pool = (k * 4).max(30);
    let vpool = if usecase.is_some() { pool * 6 } else { pool };

    let vec_ids: Vec<u64> = if r.vstore.is_empty() {
        Vec::new()
    } else {
        let qv = r.embedder.embed(&[query.to_string()])?;
        r.vstore
            .search(&qv[0], vpool)?
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    };
    let lex_ids = r.mstore.lexical_search(query, usecase, pool)?;

    let mut rrf: HashMap<u64, f32> = HashMap::new();
    for (rank, id) in vec_ids.iter().enumerate() {
        *rrf.entry(*id).or_default() += 1.0 / (RRF_K + rank as f32);
    }
    for (rank, id) in lex_ids.iter().enumerate() {
        *rrf.entry(*id).or_default() += 1.0 / (RRF_K + rank as f32);
    }
    if rrf.is_empty() {
        return Ok(Vec::new());
    }

    let mut fused: Vec<(u64, f32)> = rrf.into_iter().collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1));
    let fused_score: HashMap<u64, f32> = fused.iter().copied().collect();
    let cand_ids: Vec<u64> = fused.into_iter().map(|(id, _)| id).collect();

    let mut recs = r.mstore.get_by_ids(&cand_ids)?;
    if let Some(u) = usecase {
        recs.retain(|rec| rec.usecase == u);
    }
    if recs.is_empty() {
        return Ok(Vec::new());
    }
    recs.sort_by(|a, b| {
        let sa = fused_score.get(&a.chunk_id).copied().unwrap_or(0.0);
        let sb = fused_score.get(&b.chunk_id).copied().unwrap_or(0.0);
        sb.total_cmp(&sa)
    });

    match r.reranker {
        Some(reranker) => {
            recs.truncate(RERANK_CAP);
            let docs: Vec<String> = recs.iter().map(|rec| rec.block.clone()).collect();
            let scores = reranker.rerank(query, &docs)?;
            let mut scored: Vec<SearchHit> = recs
                .into_iter()
                .zip(scores)
                .map(|(rec, logit)| hit(rec, sigmoid(logit)))
                .collect();
            scored.sort_by(|a, b| b.score.total_cmp(&a.score));
            scored.truncate(k);
            Ok(scored)
        }
        None => {
            let mut hits: Vec<SearchHit> = recs
                .into_iter()
                .map(|rec| {
                    let s = fused_score.get(&rec.chunk_id).copied().unwrap_or(0.0) * RRF_K / 2.0;
                    hit(rec, s)
                })
                .collect();
            hits.truncate(k);
            Ok(hits)
        }
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}
