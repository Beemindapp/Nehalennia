use anyhow::{Result, anyhow};
use neh_core::VectorStore;
use std::path::{Path, PathBuf};
use usearch::{Index, IndexOptions, MetricKind, ScalarKind};

pub struct UsearchStore {
    index: Index,
    path: PathBuf,
    dim: usize,
    removed_since_rebuild: usize,
}

/// usearch 2.25 never clears the tombstones `remove` leaves in its key lookup table while
/// the index stays in memory. Once no empty slot is left, the next `remove` probes forever
/// and holds the project lock with it. Loading rebuilds that table, so the store reloads
/// itself from a buffer long before the tombstones can fill it.
const REBUILD_MIN_REMOVALS: usize = 64;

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
        Ok(Self {
            index,
            path,
            dim,
            removed_since_rebuild: 0,
        })
    }

    pub fn clear(&mut self) -> Result<()> {
        self.index = new_index(self.dim)?;
        self.removed_since_rebuild = 0;
        Ok(())
    }

    fn rebuild(&mut self) -> Result<()> {
        let mut buf = vec![0u8; self.index.serialized_length()];
        self.index
            .save_to_buffer(&mut buf)
            .map_err(|e| anyhow!("usearch save_to_buffer: {e}"))?;
        let fresh = new_index(self.dim)?;
        fresh
            .load_from_buffer(&buf)
            .map_err(|e| anyhow!("usearch load_from_buffer: {e}"))?;
        self.index = fresh;
        self.removed_since_rebuild = 0;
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
        let removed = self
            .index
            .remove(key)
            .map_err(|e| anyhow!("usearch remove: {e}"))?;
        self.removed_since_rebuild += removed;
        if self.removed_since_rebuild >= REBUILD_MIN_REMOVALS.max(self.index.size() / 8) {
            self.rebuild()?;
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn churn_never_wedges_remove() {
        let path = std::env::temp_dir().join(format!("neh-churn-{}.usearch", std::process::id()));
        let mut s = UsearchStore::open(&path, 4).unwrap();
        let live = 200u64;
        for k in 0..live {
            s.add(k, &[k as f32, 1.0, 2.0, 3.0]).unwrap();
        }
        for k in live..live + 50_000 {
            s.remove(k - live).unwrap();
            s.add(k, &[k as f32, 1.0, 2.0, 3.0]).unwrap();
        }
        assert_eq!(s.len(), live as usize);
        let hits = s
            .search(&[49_999.0 + live as f32, 1.0, 2.0, 3.0], 1)
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    #[ignore = "needs NEH_CHURN_INDEX=<copy of a real vectors.usearch> and NEH_CHURN_DIM"]
    fn churn_real_index() {
        let path = std::env::var("NEH_CHURN_INDEX").unwrap();
        let dim: usize = std::env::var("NEH_CHURN_DIM").unwrap().parse().unwrap();
        let rounds: u64 = std::env::var("NEH_CHURN_ROUNDS")
            .map(|r| r.parse().unwrap())
            .unwrap_or(200_000);
        let mut s = UsearchStore::open(&path, dim).unwrap();
        let before = s.len();
        let base = 1u64 << 40;
        let v: Vec<f32> = (0..dim).map(|i| i as f32).collect();
        let started = std::time::Instant::now();
        for k in 0..rounds {
            s.add(base + k, &v).unwrap();
            if k >= 500 {
                s.remove(base + k - 500).unwrap();
            }
        }
        eprintln!(
            "{rounds} adds + {} removes on {before} vectors in {:?}",
            rounds - 500,
            started.elapsed()
        );
        assert_eq!(s.len(), before + 500);
        assert_eq!(s.search(&v, 1).unwrap().len(), 1);
    }
}
