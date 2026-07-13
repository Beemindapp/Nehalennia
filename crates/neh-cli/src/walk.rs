use ignore::WalkBuilder;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &[
    "third_party",
    "vendor",
    "node_modules",
    "target",
    "dist",
    "build",
    ".git",
];

const SKIP_EXT: &[&str] = &[
    "lock",
    "png",
    "jpg",
    "jpeg",
    "gif",
    "webp",
    "ico",
    "svg",
    "pdf",
    "zip",
    "gz",
    "tar",
    "bz2",
    "xz",
    "wasm",
    "so",
    "dylib",
    "dll",
    "a",
    "o",
    "bin",
    "exe",
    "class",
    "jar",
    "ttf",
    "otf",
    "woff",
    "woff2",
    "eot",
    "mp4",
    "mp3",
    "wav",
    "db",
    "sqlite",
    "sqlite-wal",
    "sqlite-shm",
    "onnx",
    "pack",
    "idx",
    "parquet",
];

pub struct FileItem {
    pub abs: PathBuf,
    pub rel: String,
    pub lang: String,
    pub usecase: String,
}

fn is_min_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.contains(".min."))
        .unwrap_or(false)
}

fn classify(rel: &str, ext: &str) -> String {
    let low = rel.to_lowercase();
    if low.contains("/test")
        || low.contains("test/")
        || low.contains("_test.")
        || low.contains("/spec")
        || low.contains(".spec.")
        || low.contains(".test.")
    {
        return "tests".into();
    }
    match ext {
        "toml" | "yaml" | "yml" | "json" | "ini" | "cfg" | "conf" | "env" | "properties" => {
            "config".into()
        }
        "md" | "txt" | "rst" | "adoc" => "docs".into(),
        _ => "code".into(),
    }
}

pub fn walk(root: &Path, includes: &[String]) -> Vec<FileItem> {
    let bases: Vec<PathBuf> = if includes.is_empty() {
        vec![root.to_path_buf()]
    } else {
        includes.iter().map(|i| root.join(i)).collect()
    };

    let mut items = Vec::new();
    for base in bases {
        let mut wb = WalkBuilder::new(&base);
        wb.add_custom_ignore_filename(".codefinderignore");
        wb.hidden(true);
        wb.filter_entry(|e| {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                && let Some(name) = e.file_name().to_str()
            {
                return !SKIP_DIRS.contains(&name);
            }
            true
        });

        for entry in wb.build().filter_map(|e| e.ok()) {
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let abs = entry.path().to_path_buf();
            let ext = abs
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            if SKIP_EXT.contains(&ext.as_str()) || is_min_file(&abs) {
                continue;
            }
            let rel = abs
                .strip_prefix(root)
                .map(|r| r.to_string_lossy().to_string())
                .unwrap_or_else(|_| abs.to_string_lossy().to_string());
            let usecase = classify(&rel, &ext);
            items.push(FileItem {
                abs,
                rel,
                lang: ext,
                usecase,
            });
        }
    }
    items
}
