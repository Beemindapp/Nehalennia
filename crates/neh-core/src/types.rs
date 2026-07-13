use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub symbol: String,
    pub start_line: u32,
    pub end_line: u32,
    pub block: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkRecord {
    pub chunk_id: u64,
    pub usecase: String,
    pub path: String,
    pub lang: String,
    pub symbol: String,
    pub start_line: u32,
    pub end_line: u32,
    pub file_hash: String,
    pub block: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub symbol: String,
    pub lang: String,
    pub usecase: String,
    pub score: f32,
    pub file_hash: String,
    pub stale: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stats {
    pub chunks: u64,
    pub files: u64,
}
