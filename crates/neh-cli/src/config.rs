use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Serialize)]
pub struct Config {
    pub models: Models,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub mcp: Mcp,
}

#[derive(Debug, Deserialize, Serialize, Default)]
pub struct Mcp {
    #[serde(default)]
    pub default_project: Option<String>,
    #[serde(default)]
    pub tool_description: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Models {
    pub embed_dir: PathBuf,
    #[serde(default = "default_variant")]
    pub embed_variant: String,
    #[serde(default)]
    pub rerank_dir: Option<PathBuf>,
    #[serde(default = "default_threads")]
    pub threads: usize,
}

fn default_variant() -> String {
    "quantized".into()
}

fn default_threads() -> usize {
    2
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Project {
    pub name: String,
    pub root: PathBuf,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        let p = config_path()?;
        let text = std::fs::read_to_string(&p)
            .with_context(|| format!("read config {p:?} — run `neha init` first"))?;
        toml::from_str(&text).with_context(|| format!("parse config {p:?}"))
    }

    pub fn find_project(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }
}

fn project_dirs() -> Result<directories::ProjectDirs> {
    directories::ProjectDirs::from("", "", "nehalennia").context("cannot resolve home dir")
}

pub fn config_path() -> Result<PathBuf> {
    Ok(project_dirs()?.config_dir().join("config.toml"))
}

pub fn data_dir() -> Result<PathBuf> {
    Ok(project_dirs()?.data_dir().to_path_buf())
}

pub fn existing_project_paths(name: &str) -> Result<(PathBuf, PathBuf)> {
    let d = data_dir()?.join(name);
    let meta = d.join("meta.sqlite");
    if !meta.exists() {
        anyhow::bail!("project {name:?} has no index yet; run `neha index {name}` first");
    }
    Ok((meta, d.join("vectors.usearch")))
}

pub fn project_paths(name: &str) -> Result<(PathBuf, PathBuf)> {
    let d = data_dir()?.join(name);
    std::fs::create_dir_all(&d)?;
    Ok((d.join("meta.sqlite"), d.join("vectors.usearch")))
}

pub fn lock_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("neha.lock"))
}

/// Exclusive, kernel-held lock on the data dir: one holder only — the daemon, or a one-shot
/// `neha index` while the daemon is down. The socket alone was not enough of a guard: two
/// starters could each unlink the other's socket and then write the same SQLite and usearch
/// files, which leaves one daemon spinning on a lock it will never get while its clients
/// wait forever.
pub struct InstanceLock {
    _file: std::fs::File,
}

impl InstanceLock {
    /// `Ok(None)` means someone else holds it (then `holder_pid` says who).
    pub fn acquire() -> Result<Option<Self>> {
        Self::acquire_at(&lock_path()?)
    }

    pub fn acquire_at(path: &std::path::Path) -> Result<Option<Self>> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
            .with_context(|| format!("open lock {path:?}"))?;
        match file.try_lock() {
            Ok(()) => {
                use std::io::Write as _;
                let mut f = &file;
                let _ = f.set_len(0);
                let _ = writeln!(&mut f, "{}", std::process::id());
                Ok(Some(Self { _file: file }))
            }
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(anyhow::anyhow!("lock {path:?}: {e}")),
        }
    }

    pub fn holder_pid() -> Option<u32> {
        std::fs::read_to_string(lock_path().ok()?)
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// "pid 1234", or a vaguer phrase when the holder did not get to write its pid.
    pub fn holder_desc() -> String {
        match Self::holder_pid() {
            Some(pid) => format!("pid {pid}"),
            None => "an unknown process".to_string(),
        }
    }
}

/// One fixed path for every caller. It used to follow `$XDG_RUNTIME_DIR`, which a login
/// shell sets and a service does not, so two daemons ran side by side, each with its own
/// (possibly stale) project list.
pub fn socket_path() -> Result<PathBuf> {
    let dir = data_dir()?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("neha.sock"))
}

pub fn embed_dim(embed_dir: &Path) -> usize {
    std::fs::read_to_string(embed_dir.join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("hidden_size").and_then(|h| h.as_u64()))
        .map(|h| h as usize)
        .unwrap_or(384)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_without_mcp_table() {
        let src = "[models]\nembed_dir = \"/tmp/m\"\n";
        let cfg: Config = toml::from_str(src).unwrap();
        assert!(cfg.mcp.default_project.is_none());
        assert!(cfg.mcp.tool_description.is_none());
        assert!(cfg.projects.is_empty());
    }

    #[test]
    fn parses_mcp_table() {
        let src = "[models]\nembed_dir = \"/tmp/m\"\n[mcp]\ndefault_project = \"x\"\n";
        let cfg: Config = toml::from_str(src).unwrap();
        assert_eq!(cfg.mcp.default_project.as_deref(), Some("x"));
    }

    #[test]
    fn only_one_instance_lock_holder() {
        let dir = std::env::temp_dir().join(format!("neha-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("neha.lock");

        let first = InstanceLock::acquire_at(&path).unwrap();
        assert!(first.is_some(), "first holder must get the lock");
        assert!(
            InstanceLock::acquire_at(&path).unwrap().is_none(),
            "second holder must be refused while the first lives"
        );

        drop(first);
        assert!(
            InstanceLock::acquire_at(&path).unwrap().is_some(),
            "lock must be free again once the holder is gone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
