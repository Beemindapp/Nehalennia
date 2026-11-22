use anyhow::{Context, Result};
use neh_core::{Chunk, ChunkRecord, MetaStore, Stats};
use rusqlite::{Connection, params, params_from_iter};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chunks (
    chunk_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    uid        TEXT UNIQUE,
    usecase    TEXT NOT NULL,
    path       TEXT NOT NULL,
    lang       TEXT,
    symbol     TEXT,
    start_line INTEGER NOT NULL,
    end_line   INTEGER NOT NULL,
    file_hash  TEXT NOT NULL,
    block      TEXT,
    indexed_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_chunks_path ON chunks(path);
CREATE TABLE IF NOT EXISTS files (
    path       TEXT PRIMARY KEY,
    file_hash  TEXT NOT NULL,
    n_chunks   INTEGER,
    indexed_at INTEGER
);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(block, tokenize = \"unicode61 tokenchars '_'\");
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT
);
";

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).context("open sqlite")?;
        // A second process (an old daemon, a one-shot index) can hold the write lock for a
        // moment; wait for it instead of failing or retrying in a loop.
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL").ok();
        conn.execute_batch(SCHEMA).context("init schema")?;
        Ok(Self { conn })
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn fts_query(query: &str) -> String {
    let terms: Vec<String> = query
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| t.len() >= 2)
        .map(|t| format!("\"{}\"", t.to_lowercase()))
        .collect();
    terms.join(" OR ")
}

impl MetaStore for SqliteStore {
    fn insert_chunk(
        &self,
        path: &str,
        usecase: &str,
        lang: &str,
        file_hash: &str,
        chunk: &Chunk,
    ) -> Result<u64> {
        let uid = format!("{path}:{}", chunk.start_line);
        self.conn.execute(
            "INSERT INTO chunks
                (uid, usecase, path, lang, symbol, start_line, end_line, file_hash, block, indexed_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                uid, usecase, path, lang, chunk.symbol,
                chunk.start_line, chunk.end_line, file_hash, chunk.block, now()
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "INSERT INTO chunks_fts(rowid, block) VALUES (?1, ?2)",
            params![id, chunk.block],
        )?;
        Ok(id as u64)
    }

    fn delete_by_path(&self, path: &str) -> Result<Vec<u64>> {
        let ids: Vec<u64> = {
            let mut stmt = self
                .conn
                .prepare("SELECT chunk_id FROM chunks WHERE path = ?1")?;
            let rows = stmt.query_map([path], |r| r.get::<_, i64>(0))?;
            rows.filter_map(|r| r.ok().map(|v| v as u64)).collect()
        };
        self.conn
            .execute("DELETE FROM chunks WHERE path = ?1", [path])?;
        for id in &ids {
            self.conn
                .execute("DELETE FROM chunks_fts WHERE rowid = ?1", [*id as i64])?;
        }
        Ok(ids)
    }

    fn lexical_search(&self, query: &str, usecase: Option<&str>, k: usize) -> Result<Vec<u64>> {
        let match_expr = fts_query(query);
        if match_expr.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT chunks_fts.rowid FROM chunks_fts JOIN chunks c ON c.chunk_id = chunks_fts.rowid
             WHERE chunks_fts MATCH ?1 AND (?2 IS NULL OR c.usecase = ?2)
             ORDER BY rank LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![match_expr, usecase, k as i64], |r| {
            r.get::<_, i64>(0)
        })?;
        Ok(rows.filter_map(|r| r.ok().map(|v| v as u64)).collect())
    }

    fn get_by_ids(&self, ids: &[u64]) -> Result<Vec<ChunkRecord>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT chunk_id, usecase, path, lang, symbol, start_line, end_line, file_hash, block
             FROM chunks WHERE chunk_id IN ({placeholders})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(ids.iter().map(|&x| x as i64)), |r| {
            Ok(ChunkRecord {
                chunk_id: r.get::<_, i64>(0)? as u64,
                usecase: r.get(1)?,
                path: r.get(2)?,
                lang: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                symbol: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                start_line: r.get::<_, i64>(5)? as u32,
                end_line: r.get::<_, i64>(6)? as u32,
                file_hash: r.get::<_, String>(7)?,
                block: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn file_hash(&self, path: &str) -> Result<Option<String>> {
        let v = self
            .conn
            .query_row("SELECT file_hash FROM files WHERE path = ?1", [path], |r| {
                r.get::<_, String>(0)
            })
            .ok();
        Ok(v)
    }

    fn upsert_file(&self, path: &str, file_hash: &str, n_chunks: usize) -> Result<()> {
        self.conn.execute(
            "INSERT INTO files (path, file_hash, n_chunks, indexed_at) VALUES (?1,?2,?3,?4)
             ON CONFLICT(path) DO UPDATE SET file_hash=?2, n_chunks=?3, indexed_at=?4",
            params![path, file_hash, n_chunks as i64, now()],
        )?;
        Ok(())
    }

    fn delete_file(&self, path: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    fn all_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM files")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn all_files(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT path, file_hash FROM files")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn all_chunks(&self) -> Result<Vec<(u64, String)>> {
        let mut stmt = self.conn.prepare("SELECT chunk_id, block FROM chunks")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn get_meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .ok())
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, value],
        )?;
        Ok(())
    }

    fn stats(&self) -> Result<Stats> {
        let chunks: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?;
        let files: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
        Ok(Stats {
            chunks: chunks as u64,
            files: files as u64,
        })
    }
}
