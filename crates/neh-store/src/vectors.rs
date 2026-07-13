use anyhow::{Result, anyhow};
use neh_core::VectorStore;
use std::path::{Path, PathBuf};
use usearch::{Index, IndexOptions, MetricKind, ScalarKind};

pub struct UsearchStore {
    index: Index,
    path: PathBuf,
    dim: usize,
}

fn new_index(dim: usize) -> Result<Index> {
    let options = IndexOptions {
        dimensions: dim,
        metric: MetricKind::Cos,
        quantization: ScalarKind::F32,
        ..Default::default()
    };
    let index = Index::new(&options).map_err(|e| anyhow!("usearch new: {e}"))?;
    index
        .reserve(1024)
        .map_err(|e| anyhow!("usearch reserve: {e}"))?;
    Ok(index)
}

impl UsearchStore {
    pub fn open(path: impl AsRef<Path>, dim: usize) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let index = new_index(dim)?;
        if path.exists() {
            index
                .load(path.to_str().ok_or_else(|| anyhow!("bad index path"))?)
                .map_err(|e| anyhow!("usearch load: {e}"))?;
        }
        Ok(Self { index, path, dim })
    }

    pub fn clear(&mut self) -> Result<()> {
        self.index = new_index(self.dim)?;
        Ok(())
    }

    fn ensure_capacity(&self, extra: usize) -> Result<()> {
        let needed = self.index.size() + extra;
        if needed > self.index.capacity() {
            let grow = needed.next_power_of_two().max(1024);
            self.index
                .reserve(grow)
                .map_err(|e| anyhow!("usearch reserve: {e}"))?;
        }
        Ok(())
    }
}

impl VectorStore for UsearchStore {
    fn add(&mut self, key: u64, vector: &[f32]) -> Result<()> {
        self.ensure_capacity(1)?;
        self.index
            .add(key, vector)
            .map_err(|e| anyhow!("usearch add: {e}"))
    }

    fn remove(&mut self, key: u64) -> Result<()> {
        self.index
            .remove(key)
            .map(|_| ())
            .map_err(|e| anyhow!("usearch remove: {e}"))
    }

    fn search(&self, vector: &[f32], k: usize) -> Result<Vec<(u64, f32)>> {
        let m = self
            .index
            .search(vector, k)
            .map_err(|e| anyhow!("usearch search: {e}"))?;
        Ok(m.keys.into_iter().zip(m.distances).collect())
    }

    fn save(&self) -> Result<()> {
        self.index
            .save(
                self.path
                    .to_str()
                    .ok_or_else(|| anyhow!("bad index path"))?,
            )
            .map_err(|e| anyhow!("usearch save: {e}"))
    }

    fn len(&self) -> usize {
        self.index.size()
    }
}
