mod config;
mod connect;
mod mcp;
mod models;
mod serve;
mod walk;

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand};
use config::{Config, Project};
use neh_core::chunker::ChunkConfig;
use neh_core::index::{IndexOutcome, index_file, remove_file};
use neh_core::search::{Retrieval, search_hybrid};
use neh_core::{Embedder, MetaStore, SearchHit, VectorStore};
use neh_embed::{OnnxEmbedder, OnnxReranker};
use neh_store::{SqliteStore, UsearchStore};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const SCHEMA_VERSION: &str = "2";

fn fingerprint(cfg: &Config, dim: usize) -> String {
    let c = ChunkConfig::default();
    let model = cfg
        .models
        .embed_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?");
    format!(
        "v{SCHEMA_VERSION}|{model}|{}|dim={dim}|chunk={},{},{},{}",
        cfg.models.embed_variant, c.target_lines, c.max_lines, c.overlap, c.min_lines
    )
}

fn check_fingerprint(mstore: &SqliteStore, cfg: &Config, dim: usize) -> Result<()> {
    let fp = fingerprint(cfg, dim);
    match mstore.get_meta("fingerprint")? {
        None => mstore.set_meta("fingerprint", &fp)?,
        Some(stored) if stored == fp => {}
        Some(stored) => {
            return Err(anyhow!(
                "index was built with different settings:\n  stored: {stored}\n  now:    {fp}\n\
                 delete the project's index dir and re-run `neha index`."
            ));
        }
    }
    Ok(())
}

fn mark_stale(hits: &mut [SearchHit], root: &Path) {
    for h in hits.iter_mut() {
        match std::fs::read(root.join(&h.path)) {
            Ok(bytes) => h.stale = blake3::hash(&bytes).to_hex().to_string() != h.file_hash,
            Err(_) => h.stale = true,
        }
    }
}

#[derive(Parser)]
#[command(name = "neha", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    Init {
        #[arg(long, default_value = "./models")]
        models_root: PathBuf,
    },
    Index {
        name: String,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long = "include")]
        include: Vec<String>,
    },
    Search {
        query: String,
        #[arg(long, short)]
        project: String,
        #[arg(long, short, default_value_t = 8)]
        k: usize,
        #[arg(long)]
        usecase: Option<String>,
        #[arg(long)]
        no_rerank: bool,
        #[arg(long)]
        json: bool,
    },
    Watch {
        name: String,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long = "include")]
        include: Vec<String>,
    },
    Stats {
        #[arg(long)]
        project: Option<String>,
    },
    Mcp,
    Serve,
    Daemon,
    Connect,
    Compact {
        name: String,
    },
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    Pull {
        name: String,
        #[arg(long, default_value = "./models")]
        models_root: PathBuf,
    },
}

fn main() -> Result<()> {
    unsafe {
        std::env::set_var("RAYON_NUM_THREADS", "2");
        std::env::set_var("OMP_NUM_THREADS", "2");
    }
    match Cli::parse().cmd {
        Cmd::Init { models_root } => cmd_init(models_root),
        Cmd::Index {
            name,
            root,
            include,
        } => cmd_index(name, root, include),
        Cmd::Watch {
            name,
            root,
            include,
        } => cmd_watch(name, root, include),
        Cmd::Search {
            query,
            project,
            k,
            usecase,
            no_rerank,
            json,
        } => cmd_search(query, project, k, usecase, no_rerank, json),
        Cmd::Stats { project } => cmd_stats(project),
        Cmd::Mcp => mcp::run(),
        Cmd::Serve => serve::run(),
        Cmd::Daemon => serve::run_daemon(),
        Cmd::Connect => connect::run(),
        Cmd::Compact { name } => cmd_compact(name),
        Cmd::Models {
            cmd: ModelsCmd::Pull { name, models_root },
        } => {
            let dir = models::pull(&name, &models_root)?;
            println!("pulled to {dir:?}");
            println!("set this in config.toml under [models], e.g. embed_dir = {dir:?}");
            Ok(())
        }
    }
}

fn cmd_init(models_root: PathBuf) -> Result<()> {
    let root = models_root
        .canonicalize()
        .unwrap_or(models_root)
        .to_string_lossy()
        .to_string();
    let template = format!(
        "# Nehalennia config\n\
         [models]\n\
         embed_dir = \"{root}/granite-embedding-small-r2\"\n\
         embed_variant = \"quantized\"   # or \"fp32\"\n\
         rerank_dir = \"{root}/jina-reranker-v2\"\n\
         threads = 2                     # ONNX intra-op threads; keep low\n\n\
         # Register projects, then `neha index <name>`:\n\
         # [[projects]]\n\
         # name = \"my-app\"\n\
         # root = \"/abs/path/to/repo\"\n\
         # include = [\"src\", \"server\"]\n\
         # exclude = [\"scraped/\", \"*.snap\"]   # gitignore-style globs, on top of .gitignore\n\n\
         # Optional, helps coding agents call the MCP tool:\n\
         # [mcp]\n\
         # default_project = \"my-app\"   # search_code uses this when 'project' is omitted\n\
         # tool_description = \"\"          # override the built-in search_code description\n"
    );
    let path = config::config_path()?;
    if path.exists() {
        return Err(anyhow!(
            "{path:?} already exists; edit it, or delete it first to regenerate"
        ));
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(&path, template)?;
    println!("wrote {path:?}");
    Ok(())
}

fn resolve_project(
    cfg: &Config,
    name: &str,
    root: Option<PathBuf>,
    include: Vec<String>,
) -> Result<Project> {
    match root {
        Some(root) => Ok(Project {
            name: name.to_string(),
            root,
            include,
            exclude: Vec::new(),
        }),
        None => cfg
            .find_project(name)
            .cloned()
            .ok_or_else(|| anyhow!("no project '{name}' in config; pass --root for ad-hoc")),
    }
}

fn open_embedder(cfg: &Config) -> Result<(OnnxEmbedder, usize)> {
    let dim = config::embed_dim(&cfg.models.embed_dir);
    let embedder = OnnxEmbedder::open(
        &cfg.models.embed_dir,
        &cfg.models.embed_variant,
        dim,
        cfg.models.threads,
    )
    .context("open embedder")?;
    Ok((embedder, dim))
}

#[derive(Default)]
struct IndexSummary {
    indexed: usize,
    unchanged: usize,
    chunks: usize,
    pruned: usize,
}

fn index_pass(
    project: &Project,
    embedder: &OnnxEmbedder,
    mstore: &SqliteStore,
    vstore: &mut UsearchStore,
    chunk_cfg: &ChunkConfig,
) -> Result<IndexSummary> {
    if !project.root.is_dir() {
        return Err(anyhow!(
            "project root {:?} is not a directory; refusing to index (would prune everything)",
            project.root
        ));
    }
    let files = walk::walk(&project.root, &project.include, &project.exclude);
    let mut seen: HashSet<String> = HashSet::new();
    let mut s = IndexSummary::default();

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
        match index_file(
            &f.rel, &f.usecase, &f.lang, &content, &hash, embedder, vstore, mstore, chunk_cfg,
        )? {
            IndexOutcome::Unchanged => s.unchanged += 1,
            IndexOutcome::Indexed { chunks } => {
                s.indexed += 1;
                s.chunks += chunks;
            }
        }
    }

    for path in mstore.all_paths()? {
        if !seen.contains(&path) {
            remove_file(&path, vstore, mstore)?;
            s.pruned += 1;
        }
    }
    vstore.save()?;
    Ok(s)
}

fn cmd_index(name: String, root: Option<PathBuf>, include: Vec<String>) -> Result<()> {
    let cfg = Config::load()?;
    let project = resolve_project(&cfg, &name, root, include)?;

    // While the daemon runs it owns the index, and it is also the only process that can
    // write it safely. Forward the request instead of opening a second writer.
    let _lock = match config::InstanceLock::acquire()? {
        Some(lock) => lock,
        None => {
            return match crate::connect::request_reindex(&project.name)? {
                Some(report) => {
                    println!("{report}");
                    Ok(())
                }
                None => Err(anyhow!(
                    "another process holds the index ({}) and the daemon did not answer; \
                     stop it (systemctl stop nehalennia) and retry",
                    config::InstanceLock::holder_desc()
                )),
            };
        }
    };

    let (embedder, dim) = open_embedder(&cfg)?;
    let (meta_path, vec_path) = config::project_paths(&project.name)?;
    let mstore = SqliteStore::open(&meta_path)?;
    check_fingerprint(&mstore, &cfg, dim)?;
    let mut vstore = UsearchStore::open(&vec_path, dim)?;

    let s = index_pass(
        &project,
        &embedder,
        &mstore,
        &mut vstore,
        &ChunkConfig::default(),
    )?;
    let stats = mstore.stats()?;
    println!(
        "{}: indexed {} files ({} unchanged, {} pruned), +{} chunks; {} chunks / {} files total",
        project.name, s.indexed, s.unchanged, s.pruned, s.chunks, stats.chunks, stats.files
    );
    Ok(())
}

fn cmd_watch(name: String, root: Option<PathBuf>, include: Vec<String>) -> Result<()> {
    use notify_debouncer_full::new_debouncer;
    use notify_debouncer_full::notify::RecursiveMode;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let cfg = Config::load()?;
    let project = resolve_project(&cfg, &name, root, include)?;
    let _lock = config::InstanceLock::acquire()?.ok_or_else(|| {
        anyhow!(
            "the index is owned by another process ({}); the daemon already watches \
             every project, so `neha watch` is not needed while it runs",
            config::InstanceLock::holder_desc()
        )
    })?;
    let (embedder, dim) = open_embedder(&cfg)?;
    let (meta_path, vec_path) = config::project_paths(&project.name)?;
    let mstore = SqliteStore::open(&meta_path)?;
    check_fingerprint(&mstore, &cfg, dim)?;
    let mut vstore = UsearchStore::open(&vec_path, dim)?;
    let chunk_cfg = ChunkConfig::default();

    let s = index_pass(&project, &embedder, &mstore, &mut vstore, &chunk_cfg)?;
    println!(
        "watch {}: initial pass — {} indexed, {} unchanged, {} pruned",
        project.name, s.indexed, s.unchanged, s.pruned
    );

    let bases: Vec<PathBuf> = if project.include.is_empty() {
        vec![project.root.clone()]
    } else {
        project
            .include
            .iter()
            .map(|i| project.root.join(i))
            .collect()
    };

    let (tx, rx) = channel();
    let mut debouncer =
        new_debouncer(Duration::from_secs(2), None, tx).map_err(|e| anyhow!("watcher: {e}"))?;
    for base in &bases {
        debouncer
            .watch(base, RecursiveMode::Recursive)
            .map_err(|e| anyhow!("watch {base:?}: {e}"))?;
    }
    println!("watching {} path(s); Ctrl-C to stop", bases.len());

    for result in rx {
        match result {
            Ok(events) if !events.is_empty() => {
                match index_pass(&project, &embedder, &mstore, &mut vstore, &chunk_cfg) {
                    Ok(s) if s.indexed > 0 || s.pruned > 0 => println!(
                        "updated: {} files re-indexed, {} pruned (+{} chunks)",
                        s.indexed, s.pruned, s.chunks
                    ),
                    Ok(_) => {}
                    Err(e) => eprintln!("index error: {e}"),
                }
            }
            Ok(_) => {}
            Err(errs) => eprintln!("watch errors: {errs:?}"),
        }
    }
    Ok(())
}

fn cmd_search(
    query: String,
    project: String,
    k: usize,
    usecase: Option<String>,
    no_rerank: bool,
    json: bool,
) -> Result<()> {
    let cfg = Config::load()?;
    let (embedder, dim) = open_embedder(&cfg)?;
    let (meta_path, vec_path) = config::existing_project_paths(&project)?;
    let mstore = SqliteStore::open(&meta_path)?;
    check_fingerprint(&mstore, &cfg, dim)?;
    let vstore = UsearchStore::open(&vec_path, dim)?;

    let reranker = match (&cfg.models.rerank_dir, no_rerank) {
        (Some(dir), false) if dir.exists() => {
            Some(OnnxReranker::open(dir, cfg.models.threads).context("open reranker")?)
        }
        _ => None,
    };
    let retrieval = Retrieval {
        embedder: &embedder,
        reranker: reranker.as_ref().map(|r| r as &dyn neh_core::Reranker),
        vstore: &vstore,
        mstore: &mstore,
    };
    let mut hits = search_hybrid(&retrieval, &query, k, usecase.as_deref())?;
    if let Some(p) = cfg.find_project(&project) {
        mark_stale(&mut hits, &p.root);
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&hits)?);
    } else if hits.is_empty() {
        eprintln!("no results (is the project indexed?)");
    } else {
        for h in &hits {
            let flag = if h.stale {
                "  [STALE: file changed since index]"
            } else {
                ""
            };
            println!(
                "{:.3}  {}:{}-{}  {}{}",
                h.score, h.path, h.start_line, h.end_line, h.symbol, flag
            );
        }
    }
    Ok(())
}

fn cmd_compact(name: String) -> Result<()> {
    let cfg = Config::load()?;
    let _lock = config::InstanceLock::acquire()?.ok_or_else(|| {
        anyhow!(
            "the index is owned by another process ({}); stop the daemon first \
             (systemctl stop nehalennia)",
            config::InstanceLock::holder_desc()
        )
    })?;
    let (embedder, dim) = open_embedder(&cfg)?;
    let (meta_path, vec_path) = config::project_paths(&name)?;
    let mstore = SqliteStore::open(&meta_path)?;
    check_fingerprint(&mstore, &cfg, dim)?;
    let mut vstore = UsearchStore::open(&vec_path, dim)?;

    let chunks = mstore.all_chunks()?;
    vstore.clear()?;
    for batch in chunks.chunks(64) {
        let blocks: Vec<String> = batch.iter().map(|(_, b)| b.clone()).collect();
        let embs = embedder.embed(&blocks)?;
        for ((id, _), emb) in batch.iter().zip(embs.iter()) {
            vstore.add(*id, emb)?;
        }
    }
    vstore.save()?;
    println!(
        "compacted {name}: rebuilt {} vectors from stored chunks",
        chunks.len()
    );
    Ok(())
}

fn cmd_stats(project: Option<String>) -> Result<()> {
    let cfg = Config::load()?;
    let names: Vec<String> = match project {
        Some(p) => vec![p],
        None => cfg.projects.iter().map(|p| p.name.clone()).collect(),
    };
    if names.is_empty() {
        eprintln!("no projects in config; pass --project <name>");
        return Ok(());
    }
    for name in names {
        let (meta_path, _) = config::existing_project_paths(&name)?;
        let stats = SqliteStore::open(&meta_path)?.stats()?;
        println!("{name}: {} chunks / {} files", stats.chunks, stats.files);
    }
    Ok(())
}
