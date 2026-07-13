use crate::types::{Chunk, ChunkRecord, Stats};
use anyhow::Result;

pub trait Embedder {
    fn dim(&self) -> usize;
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

pub trait Reranker {
    fn rerank(&self, query: &str, docs: &[String]) -> Result<Vec<f32>>;
}

pub trait VectorStore {
    fn add(&mut self, key: u64, vector: &[f32]) -> Result<()>;
    fn remove(&mut self, key: u64) -> Result<()>;
    fn search(&self, vector: &[f32], k: usize) -> Result<Vec<(u64, f32)>>;
    fn save(&self) -> Result<()>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub trait MetaStore {
    fn insert_chunk(
        &self,
        path: &str,
        usecase: &str,
        lang: &str,
        file_hash: &str,
        chunk: &Chunk,
    ) -> Result<u64>;
    fn delete_by_path(&self, path: &str) -> Result<Vec<u64>>;
    fn get_by_ids(&self, ids: &[u64]) -> Result<Vec<ChunkRecord>>;
    fn lexical_search(&self, query: &str, usecase: Option<&str>, k: usize) -> Result<Vec<u64>>;
    fn file_hash(&self, path: &str) -> Result<Option<String>>;
    fn upsert_file(&self, path: &str, file_hash: &str, n_chunks: usize) -> Result<()>;
    fn delete_file(&self, path: &str) -> Result<()>;
    fn all_paths(&self) -> Result<Vec<String>>;
    fn all_files(&self) -> Result<Vec<(String, String)>>;
    fn all_chunks(&self) -> Result<Vec<(u64, String)>>;
    fn stats(&self) -> Result<Stats>;
    fn get_meta(&self, key: &str) -> Result<Option<String>>;
    fn set_meta(&self, key: &str, value: &str) -> Result<()>;
}
