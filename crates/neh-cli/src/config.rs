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

pub fn socket_path() -> Result<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(x) if !x.is_empty() => PathBuf::from(x).join("nehalennia"),
        _ => data_dir()?,
    };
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
}
