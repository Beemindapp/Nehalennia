use crate::config::{Config, Project};
use crate::mcp::{Searcher, ServerMeta, load_engine, serve_loop, serve_stdio};
use crate::walk;
use anyhow::{Result, anyhow};
use neh_core::SearchHit;
use neh_core::chunker::ChunkConfig;
use neh_core::index::{commit_file, prepare_file, remove_file};
use neh_core::search::{Retrieval, search_hybrid};
use neh_core::{MetaStore, VectorStore};
use neh_embed::{OnnxEmbedder, OnnxReranker};
use neh_store::{SqliteStore, UsearchStore};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

struct ProjectStores {
    project: Project,
    mstore: SqliteStore,
    vstore: UsearchStore,
}

struct WarmState {
    embedder: OnnxEmbedder,
    reranker: Option<OnnxReranker>,
    projects: HashMap<String, Arc<Mutex<ProjectStores>>>,
}

pub fn run() -> Result<()> {
    let cfg = Config::load()?;
    let meta = ServerMeta::from_config(&cfg);
    let state = build_warm(&cfg)?;
    eprintln!("[serve] warm (stdio), {} project(s)", state.projects.len());
    serve_stdio(&WarmSearcher(state), &meta)
}

pub fn run_daemon() -> Result<()> {
    use std::os::unix::net::{UnixListener, UnixStream};

    let cfg = Config::load()?;
    let sock = crate::config::socket_path()?;

    if sock.exists() {
        if UnixStream::connect(&sock).is_ok() {
            eprintln!("[daemon] already running at {sock:?}");
            return Ok(());
        }
        let _ = std::fs::remove_file(&sock);
    }

    let state = build_warm(&cfg)?;
    let meta = Arc::new(ServerMeta::from_config(&cfg));
    let listener = UnixListener::bind(&sock).map_err(|e| anyhow!("bind {sock:?}: {e}"))?;
    eprintln!(
        "[daemon] listening on {sock:?}, {} project(s) warm",
        state.projects.len()
    );

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let state = state.clone();
        let meta = meta.clone();
        std::thread::spawn(move || {
            let rd = match stream.try_clone() {
                Ok(s) => std::io::BufReader::new(s),
                Err(_) => return,
            };

            let _ = serve_loop(rd, stream, &WarmSearcher(state), &meta);
        });
    }
    Ok(())
}

fn build_warm(cfg: &Config) -> Result<Arc<WarmState>> {
    if cfg.projects.is_empty() {
        return Err(anyhow!(
            "no [[projects]] registered in config (see `neha init`)"
        ));
    }
    let engine = load_engine(cfg)?;
    let dim = engine.dim;

    let mut projects = HashMap::new();
    for p in &cfg.projects {
        let (meta_path, vec_path) = crate::config::project_paths(&p.name)?;
        let mstore = SqliteStore::open(&meta_path)?;
        if let Err(e) = crate::check_fingerprint(&mstore, cfg, dim) {
            eprintln!("[serve] skipping project {}: {e:#}", p.name);
            continue;
        }
        let vstore = UsearchStore::open(&vec_path, dim)?;
        projects.insert(
            p.name.clone(),
            Arc::new(Mutex::new(ProjectStores {
                project: p.clone(),
                mstore,
                vstore,
            })),
        );
    }

    let state = Arc::new(WarmState {
        embedder: engine.embedder,
        reranker: engine.reranker,
        projects,
    });

    for ps in state.projects.values() {
        let st = state.clone();
        let ps = ps.clone();
        std::thread::spawn(move || {
            if let Err(e) = watch_project(st, ps) {
                eprintln!("[warm] watcher stopped: {e}");
            }
        });
    }
    Ok(state)
}

struct WarmSearcher(Arc<WarmState>);

impl Searcher for WarmSearcher {
    fn search(
        &self,
        query: &str,
        project: &str,
        k: usize,
        usecase: Option<&str>,
    ) -> Result<Vec<SearchHit>> {
        let ps = self
            .0
            .projects
            .get(project)
            .ok_or_else(|| anyhow!("unknown project '{project}' (not in config)"))?;
        let g = ps.lock().unwrap();
        let retrieval = Retrieval {
            embedder: &self.0.embedder,
            reranker: self
                .0
                .reranker
                .as_ref()
                .map(|r| r as &dyn neh_core::Reranker),
            vstore: &g.vstore,
            mstore: &g.mstore,
        };
        let mut hits = search_hybrid(&retrieval, query, k, usecase)?;
        let root = g.project.root.clone();
        drop(g);
        crate::mark_stale(&mut hits, &root);
        Ok(hits)
    }
}

fn watch_project(state: Arc<WarmState>, ps: Arc<Mutex<ProjectStores>>) -> Result<()> {
    use notify_debouncer_full::new_debouncer;
    use notify_debouncer_full::notify::RecursiveMode;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let chunk_cfg = ChunkConfig::default();

    reindex(&state, &ps, &chunk_cfg);

    let bases = {
        let g = ps.lock().unwrap();
        if g.project.include.is_empty() {
            vec![g.project.root.clone()]
        } else {
            g.project
                .include
                .iter()
                .map(|i| g.project.root.join(i))
                .collect::<Vec<_>>()
        }
    };

    let (tx, rx) = channel();
    let mut debouncer =
        new_debouncer(Duration::from_secs(2), None, tx).map_err(|e| anyhow!("watcher: {e}"))?;
    for base in &bases {
        debouncer
            .watch(base, RecursiveMode::Recursive)
            .map_err(|e| anyhow!("watch {base:?}: {e}"))?;
    }

    for result in rx {
        if let Ok(events) = result
            && !events.is_empty()
        {
            reindex(&state, &ps, &chunk_cfg);
        }
    }
    Ok(())
}

fn reindex(state: &WarmState, ps: &Arc<Mutex<ProjectStores>>, chunk_cfg: &ChunkConfig) {
    let (project, stored) = {
        let g = ps.lock().unwrap();
        let stored: HashMap<String, String> = g
            .mstore
            .all_files()
            .unwrap_or_default()
            .into_iter()
            .collect();
        (g.project.clone(), stored)
    };

    if !project.root.is_dir() {
        eprintln!(
            "[serve] {}: root {:?} missing, skipping reindex",
            project.name, project.root
        );
        return;
    }
    let files = walk::walk(&project.root, &project.include, &project.exclude);
    let mut seen: HashSet<String> = HashSet::new();
    let mut prepared = Vec::new();
    for f in &files {
        let content = match std::fs::read_to_string(&f.abs) {
            Ok(c) => c,
            Err(_) => continue,
        };
        if content.trim().is_empty() {
            continue;
        }
        seen.insert(f.rel.clone());
        let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
        if stored.get(&f.rel).map(String::as_str) == Some(hash.as_str()) {
            continue;
        }
        match prepare_file(
            &f.rel,
            &f.usecase,
            &f.lang,
            &content,
            &hash,
            &state.embedder,
            chunk_cfg,
        ) {
            Ok(p) => prepared.push(p),
            Err(e) => eprintln!("[serve] prepare {}: {e}", f.rel),
        }
    }
    let deleted: Vec<String> = stored
        .keys()
        .filter(|p| !seen.contains(*p))
        .cloned()
        .collect();
    if prepared.is_empty() && deleted.is_empty() {
        return;
    }

    {
        let mut g = ps.lock().unwrap();
        let g = &mut *g;
        for p in &prepared {
            if let Err(e) = commit_file(p, &mut g.vstore, &g.mstore) {
                eprintln!("[serve] commit {}: {e}", p.path);
            }
        }
        for path in &deleted {
            let _ = remove_file(path, &mut g.vstore, &g.mstore);
        }
        let _ = g.vstore.save();
    }
    eprintln!(
        "[serve] {} updated: {} files, {} pruned",
        project.name,
        prepared.len(),
        deleted.len()
    );
}
