use crate::config::{Config, Project};
use crate::mcp::{Searcher, ServerMeta, load_engine, serve_loop, serve_stdio};
use crate::walk;
use anyhow::{Result, anyhow};
use neh_core::SearchHit;
use neh_core::chunker::ChunkConfig;
use neh_core::index::{commit_file, prepare_file, remove_file};
use neh_core::search::{embed_query, gather, rank};
use neh_core::{MetaStore, VectorStore};
use neh_embed::{OnnxEmbedder, OnnxReranker};
use neh_store::{SqliteStore, UsearchStore};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

/// Longest a search waits for the project lock before it reports the index as busy.
/// The lock is only held for one file's commit, so anything longer means something is wrong
/// and an error beats a client hanging until its own timeout.
const INDEX_WAIT: Duration = Duration::from_secs(20);

struct ProjectStores {
    project: Project,
    mstore: SqliteStore,
    vstore: UsearchStore,
}

struct WarmState {
    embedder: OnnxEmbedder,
    reranker: Option<OnnxReranker>,
    projects: HashMap<String, Arc<Mutex<ProjectStores>>>,
    /// One gate per project so the watcher and an on-demand reindex never index twice.
    gates: HashMap<String, Arc<Mutex<()>>>,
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

    // Own the data dir before touching a socket or an index. Two daemons used to be able to
    // start together, unlink each other's socket and write the same files; the loser could
    // keep the project lock and never answer.
    let _instance = match crate::config::InstanceLock::acquire()? {
        Some(lock) => lock,
        None => {
            eprintln!(
                "[daemon] another daemon holds the lock ({}); exiting",
                crate::config::InstanceLock::holder_desc()
            );
            return Ok(());
        }
    };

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
        gates: projects
            .keys()
            .map(|name| (name.clone(), Arc::new(Mutex::new(()))))
            .collect(),
        projects,
    });

    for ps in state.projects.values() {
        spawn_watcher(state.clone(), ps.clone());
    }
    Ok(state)
}

fn spawn_watcher(state: Arc<WarmState>, ps: Arc<Mutex<ProjectStores>>) {
    std::thread::spawn(move || {
        if let Err(e) = watch_project(state, ps) {
            eprintln!("[warm] watcher stopped: {e}");
        }
    });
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
        // Embed before and rerank after the lock: those are the slow steps, and holding the
        // lock through them made parallel searches queue until the last ones timed out.
        let qv = embed_query(&self.0.embedder, query)?;
        let started = Instant::now();
        let g = lock_index(ps, project)?;
        let waited = started.elapsed();
        if waited > Duration::from_secs(5) {
            eprintln!(
                "[serve] warning: {project}: search waited {}ms for the index lock",
                waited.as_millis()
            );
        }
        let candidates = gather(&g.vstore, &g.mstore, Some(&qv), query, k, usecase)?;
        let root = g.project.root.clone();
        drop(g);
        let reranker = self
            .0
            .reranker
            .as_ref()
            .map(|r| r as &dyn neh_core::Reranker);
        let mut hits = rank(reranker, query, candidates, k)?;
        crate::mark_stale(&mut hits, &root);
        Ok(hits)
    }

    /// On-demand reindex over the daemon socket, so `neha index` needs no second writer.
    fn reindex(&self, project: &str) -> Result<String> {
        let ps = self
            .0
            .projects
            .get(project)
            .ok_or_else(|| anyhow!("unknown project '{project}' (not in config)"))?;
        Ok(reindex(&self.0, ps, &ChunkConfig::default()))
    }
}

fn lock_now(ps: &Arc<Mutex<ProjectStores>>) -> MutexGuard<'_, ProjectStores> {
    match ps.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Bounded wait for the project lock: a search reports "index busy" instead of hanging
/// forever behind a wedged reindex.
fn lock_index<'a>(
    ps: &'a Arc<Mutex<ProjectStores>>,
    project: &str,
) -> Result<MutexGuard<'a, ProjectStores>> {
    let deadline = Instant::now() + INDEX_WAIT;
    loop {
        match ps.try_lock() {
            Ok(g) => return Ok(g),
            Err(TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Err(TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(anyhow!(
                        "index for {project:?} has been busy for {}s (reindex stuck?); \
                         try again, or restart the daemon",
                        INDEX_WAIT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn watch_project(state: Arc<WarmState>, ps: Arc<Mutex<ProjectStores>>) -> Result<()> {
    use notify_debouncer_full::new_debouncer;
    use notify_debouncer_full::notify::RecursiveMode;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let chunk_cfg = ChunkConfig::default();
    eprintln!("[serve] initial {}", reindex(&state, &ps, &chunk_cfg));

    let bases = {
        let g = lock_now(&ps);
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
        match result {
            Ok(events) if !events.is_empty() => {
                let report = reindex(&state, &ps, &chunk_cfg);
                if report.contains(" updated: ") {
                    eprintln!("[serve] {report}");
                }
            }
            Ok(_) => {}
            Err(errs) => eprintln!("[serve] watch errors: {errs:?}"),
        }
    }
    Ok(())
}

/// One incremental pass. Returns a one-line report; also used as the daemon's reindex
/// reply, so the wording is user-facing.
fn reindex(state: &WarmState, ps: &Arc<Mutex<ProjectStores>>, chunk_cfg: &ChunkConfig) -> String {
    let (project, stored) = {
        let g = lock_now(ps);
        let stored: HashMap<String, String> = g
            .mstore
            .all_files()
            .unwrap_or_default()
            .into_iter()
            .collect();
        (g.project.clone(), stored)
    };

    // The watcher and an on-demand reindex can fire at once; one pass is enough.
    let gate = match state.gates.get(&project.name) {
        Some(g) => g.clone(),
        None => return format!("{}: no index gate", project.name),
    };
    let _gate = match gate.try_lock() {
        Ok(g) => g,
        Err(TryLockError::WouldBlock) => {
            return format!("{}: reindex already running, skipped", project.name);
        }
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
    };

    let started = Instant::now();

    if !project.root.is_dir() {
        return format!(
            "{}: root {:?} missing, skipping reindex",
            project.name, project.root
        );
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
        return format!(
            "{}: up to date ({} files checked, {}ms)",
            project.name,
            files.len(),
            started.elapsed().as_millis()
        );
    }

    // One lock per file, so searches slot in between commits of a big pass.
    for p in &prepared {
        let mut g = lock_now(ps);
        let g = &mut *g;
        if let Err(e) = commit_file(p, &mut g.vstore, &g.mstore) {
            eprintln!("[serve] commit {}: {e}", p.path);
        }
    }
    for path in &deleted {
        let mut g = lock_now(ps);
        let g = &mut *g;
        if let Err(e) = remove_file(path, &mut g.vstore, &g.mstore) {
            eprintln!("[serve] prune {path}: {e}");
        }
    }
    if let Err(e) = lock_now(ps).vstore.save() {
        eprintln!("[serve] save {}: {e}", project.name);
    }
    format!(
        "{} updated: {} files, {} pruned in {}ms ({} checked)",
        project.name,
        prepared.len(),
        deleted.len(),
        started.elapsed().as_millis(),
        files.len()
    )
}
