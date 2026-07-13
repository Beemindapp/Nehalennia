use crate::chunker::{ChunkConfig, chunk};
use crate::traits::{Embedder, MetaStore, VectorStore};
use anyhow::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexOutcome {
    Unchanged,
    Indexed { chunks: usize },
}

#[allow(clippy::too_many_arguments)]
pub fn index_file(
    path: &str,
    usecase: &str,
    lang: &str,
    content: &str,
    file_hash: &str,
    embedder: &dyn Embedder,
    vstore: &mut dyn VectorStore,
    mstore: &dyn MetaStore,
    cfg: &ChunkConfig,
) -> Result<IndexOutcome> {
    if mstore.file_hash(path)?.as_deref() == Some(file_hash) {
        return Ok(IndexOutcome::Unchanged);
    }

    for key in mstore.delete_by_path(path)? {
        vstore.remove(key)?;
    }

    let chunks = chunk(content, cfg);
    if chunks.is_empty() {
        mstore.upsert_file(path, file_hash, 0)?;
        return Ok(IndexOutcome::Indexed { chunks: 0 });
    }

    let blocks: Vec<String> = chunks.iter().map(|c| c.block.clone()).collect();
    let embeddings = embedder.embed(&blocks)?;
    debug_assert_eq!(embeddings.len(), chunks.len());

    for (c, emb) in chunks.iter().zip(embeddings.iter()) {
        let id = mstore.insert_chunk(path, usecase, lang, file_hash, c)?;
        vstore.add(id, emb)?;
    }
    mstore.upsert_file(path, file_hash, chunks.len())?;
    Ok(IndexOutcome::Indexed {
        chunks: chunks.len(),
    })
}

pub fn remove_file(path: &str, vstore: &mut dyn VectorStore, mstore: &dyn MetaStore) -> Result<()> {
    for key in mstore.delete_by_path(path)? {
        vstore.remove(key)?;
    }
    mstore.delete_file(path)?;
    Ok(())
}

pub struct PreparedFile {
    pub path: String,
    pub usecase: String,
    pub lang: String,
    pub file_hash: String,
    pub items: Vec<(crate::types::Chunk, Vec<f32>)>,
}

pub fn prepare_file(
    path: &str,
    usecase: &str,
    lang: &str,
    content: &str,
    file_hash: &str,
    embedder: &dyn Embedder,
    cfg: &ChunkConfig,
) -> Result<PreparedFile> {
    let chunks = chunk(content, cfg);
    let blocks: Vec<String> = chunks.iter().map(|c| c.block.clone()).collect();
    let embeddings = if blocks.is_empty() {
        Vec::new()
    } else {
        embedder.embed(&blocks)?
    };
    let items = chunks.into_iter().zip(embeddings).collect();
    Ok(PreparedFile {
        path: path.to_string(),
        usecase: usecase.to_string(),
        lang: lang.to_string(),
        file_hash: file_hash.to_string(),
        items,
    })
}

pub fn commit_file(
    p: &PreparedFile,
    vstore: &mut dyn VectorStore,
    mstore: &dyn MetaStore,
) -> Result<()> {
    for key in mstore.delete_by_path(&p.path)? {
        vstore.remove(key)?;
    }
    for (c, emb) in &p.items {
        let id = mstore.insert_chunk(&p.path, &p.usecase, &p.lang, &p.file_hash, c)?;
        vstore.add(id, emb)?;
    }
    mstore.upsert_file(&p.path, &p.file_hash, p.items.len())?;
    Ok(())
}
