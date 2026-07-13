use crate::config::{self, Config};
use anyhow::{Result, anyhow};
use neh_core::SearchHit;
use neh_core::search::{Retrieval, search_hybrid};
use neh_embed::{OnnxEmbedder, OnnxReranker};
use neh_store::{SqliteStore, UsearchStore};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::Mutex;

const PROTOCOL_VERSION: &str = "2024-11-05";

const DEFAULT_TOOL_DESCRIPTION: &str = "Semantic (\"by meaning\") code search over an indexed project. \
    Returns ranked file:line pointers, never the code itself; open the pointed-at file to read it. \
    Prefer this over keyword or grep search whenever you do not already know the exact identifier or \
    file name: describe in natural language what the code does, and it finds where it lives.";

pub struct ServerMeta {
    pub tool_description: String,
    pub default_project: Option<String>,
    pub project_names: Vec<String>,
}

impl ServerMeta {
    pub fn from_config(cfg: &Config) -> Self {
        ServerMeta {
            tool_description: cfg
                .mcp
                .tool_description
                .clone()
                .unwrap_or_else(|| DEFAULT_TOOL_DESCRIPTION.to_string()),
            default_project: cfg.mcp.default_project.clone(),
            project_names: cfg.projects.iter().map(|p| p.name.clone()).collect(),
        }
    }

    fn has_default(&self) -> bool {
        self.default_project.is_some() || self.project_names.len() == 1
    }

    fn resolve(&self, arg: Option<&str>) -> Option<String> {
        if let Some(a) = arg
            && !a.is_empty()
        {
            return Some(a.to_string());
        }
        if let Some(d) = &self.default_project {
            return Some(d.clone());
        }
        if self.project_names.len() == 1 {
            return Some(self.project_names[0].clone());
        }
        None
    }
}

pub trait Searcher {
    fn search(
        &self,
        query: &str,
        project: &str,
        k: usize,
        usecase: Option<&str>,
    ) -> Result<Vec<SearchHit>>;
}

pub(crate) struct Engine {
    pub embedder: OnnxEmbedder,
    pub dim: usize,
    pub reranker: Option<OnnxReranker>,
}

pub(crate) fn load_engine(cfg: &Config) -> Result<Engine> {
    let dim = config::embed_dim(&cfg.models.embed_dir);
    let embedder = OnnxEmbedder::open(
        &cfg.models.embed_dir,
        &cfg.models.embed_variant,
        dim,
        cfg.models.threads,
    )?;
    let reranker = match &cfg.models.rerank_dir {
        Some(d) if d.exists() => Some(OnnxReranker::open(d, cfg.models.threads)?),
        _ => None,
    };
    Ok(Engine {
        embedder,
        dim,
        reranker,
    })
}

pub fn run() -> Result<()> {
    let cfg = Config::load()?;
    let meta = ServerMeta::from_config(&cfg);
    let searcher = StatelessSearcher {
        cfg,
        engine: Mutex::new(None),
    };
    serve_stdio(&searcher, &meta)
}

struct StatelessSearcher {
    cfg: Config,
    engine: Mutex<Option<Engine>>,
}

impl Searcher for StatelessSearcher {
    fn search(
        &self,
        query: &str,
        project: &str,
        k: usize,
        usecase: Option<&str>,
    ) -> Result<Vec<SearchHit>> {
        let mut guard = self.engine.lock().unwrap();
        if guard.is_none() {
            *guard = Some(load_engine(&self.cfg)?);
        }
        let e = guard.as_ref().unwrap();
        let (meta_path, vec_path) = config::project_paths(project)?;
        let mstore = SqliteStore::open(&meta_path)?;
        crate::check_fingerprint(&mstore, &self.cfg, e.dim)?;
        let vstore = UsearchStore::open(&vec_path, e.dim)?;
        let retrieval = Retrieval {
            embedder: &e.embedder,
            reranker: e.reranker.as_ref().map(|r| r as &dyn neh_core::Reranker),
            vstore: &vstore,
            mstore: &mstore,
        };
        let mut hits = search_hybrid(&retrieval, query, k, usecase)?;
        if let Some(p) = self.cfg.find_project(project) {
            crate::mark_stale(&mut hits, &p.root);
        }
        Ok(hits)
    }
}

pub fn serve_stdio(searcher: &dyn Searcher, meta: &ServerMeta) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_loop(stdin.lock(), stdout.lock(), searcher, meta)
}

pub fn serve_loop<R: BufRead, W: Write>(
    reader: R,
    mut out: W,
    searcher: &dyn Searcher,
    meta: &ServerMeta,
) -> Result<()> {
    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = match req.get("id").cloned() {
            Some(id) => id,
            None => continue,
        };
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");

        let resp = match dispatch(method, req.get("params"), searcher, meta) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32603, "message": e.to_string()}
            }),
        };
        writeln!(out, "{}", serde_json::to_string(&resp)?)?;
        out.flush()?;
    }
    Ok(())
}

fn dispatch(
    method: &str,
    params: Option<&Value>,
    searcher: &dyn Searcher,
    meta: &ServerMeta,
) -> Result<Value> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "nehalennia", "version": env!("CARGO_PKG_VERSION")}
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": [tool_schema(meta)]})),
        "tools/call" => tools_call(params, searcher, meta),
        _ => Err(anyhow!("method not found: {method}")),
    }
}

fn tool_schema(meta: &ServerMeta) -> Value {
    let project_desc = if meta.has_default() {
        let d = meta
            .default_project
            .clone()
            .unwrap_or_else(|| meta.project_names[0].clone());
        format!("Name of the indexed project to search. Optional; defaults to {d:?} when omitted.")
    } else {
        format!(
            "Name of the indexed project to search. One of: {}.",
            meta.project_names.join(", ")
        )
    };
    let required = if meta.has_default() {
        json!(["query"])
    } else {
        json!(["query", "project"])
    };
    json!({
        "name": "search_code",
        "description": meta.tool_description,
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Natural-language description of the code you want to locate."},
                "project": {"type": "string", "description": project_desc},
                "k": {"type": "integer", "description": "Max results (default 8)."},
                "usecase": {"type": "string", "enum": ["code", "tests", "config", "docs"], "description": "Optional filter."}
            },
            "required": required
        }
    })
}

fn tools_call(params: Option<&Value>, searcher: &dyn Searcher, meta: &ServerMeta) -> Result<Value> {
    let params = params.ok_or_else(|| anyhow!("missing params"))?;
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    if name != "search_code" {
        return Err(anyhow!("unknown tool: {name}"));
    }
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("'query' is required"))?;
    let project = meta
        .resolve(args.get("project").and_then(|v| v.as_str()))
        .ok_or_else(|| {
            anyhow!(
                "'project' is required (no default configured); available: {}",
                meta.project_names.join(", ")
            )
        })?;
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(8) as usize;
    let usecase = args.get("usecase").and_then(|v| v.as_str());

    let hits = searcher.search(query, &project, k, usecase)?;
    Ok(
        json!({"content": [{"type": "text", "text": format_hits(query, &project, &hits)}], "isError": false}),
    )
}

pub(crate) fn format_hits(query: &str, project: &str, hits: &[SearchHit]) -> String {
    if hits.is_empty() {
        return format!("No results for {query:?} in project {project:?}.");
    }
    hits.iter()
        .map(|h| {
            let flag = if h.stale {
                "  [STALE: file changed since index]"
            } else {
                ""
            };
            format!(
                "{}:{}-{}  {}  (score {:.3}){}",
                h.path, h.start_line, h.end_line, h.symbol, h.score, flag
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(default: Option<&str>, names: &[&str]) -> ServerMeta {
        ServerMeta {
            tool_description: DEFAULT_TOOL_DESCRIPTION.to_string(),
            default_project: default.map(|s| s.to_string()),
            project_names: names.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn arg_wins_over_default() {
        let m = meta(Some("beta"), &["alpha", "beta"]);
        assert_eq!(m.resolve(Some("alpha")).as_deref(), Some("alpha"));
    }

    #[test]
    fn default_used_when_arg_absent_or_empty() {
        let m = meta(Some("beta"), &["alpha", "beta"]);
        assert_eq!(m.resolve(None).as_deref(), Some("beta"));
        assert_eq!(m.resolve(Some("")).as_deref(), Some("beta"));
    }

    #[test]
    fn sole_project_is_the_default() {
        let m = meta(None, &["only"]);
        assert!(m.has_default());
        assert_eq!(m.resolve(None).as_deref(), Some("only"));
    }

    #[test]
    fn ambiguous_without_default() {
        let m = meta(None, &["a", "b"]);
        assert!(!m.has_default());
        assert_eq!(m.resolve(None), None);
    }

    #[test]
    fn empty_without_default() {
        let m = meta(None, &[]);
        assert!(!m.has_default());
        assert_eq!(m.resolve(None), None);
    }
}
