use ignore::WalkBuilder;
use ignore::overrides::OverrideBuilder;
use std::io::Read;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &[
    "third_party",
    "vendor",
    "node_modules",
    "target",
    "dist",
    "build",
    ".git",
    "testdata",
];

const MAX_FILE_BYTES: u64 = 1024 * 1024;

const GENERATED_SUFFIXES: &[&str] = &[".pb.go", "_pb2.py", "_pb2_grpc.py", ".pb.ts", ".g.dart"];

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

fn is_generated(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if GENERATED_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        return true;
    }
    let mut head = [0u8; 2048];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    has_generated_marker(&String::from_utf8_lossy(&head[..n]))
}

fn has_generated_marker(head: &str) -> bool {
    head.lines().take(20).any(|l| {
        (l.contains("Code generated") && l.contains("DO NOT EDIT")) || l.contains("@generated")
    })
}

fn classify(rel: &str, ext: &str) -> String {
    let low = rel.to_lowercase();
    let mut parts: Vec<&str> = low.split('/').collect();
    let file = parts.pop().unwrap_or("");
    let test_dir = parts
        .iter()
        .any(|d| matches!(*d, "test" | "tests" | "spec" | "specs" | "__tests__"));
    let test_file = file.starts_with("test_")
        || file.contains("_test.")
        || file.contains(".test.")
        || file.contains(".spec.");
    if test_dir || test_file {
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

pub fn walk(root: &Path, includes: &[String], excludes: &[String]) -> Vec<FileItem> {
    let mut ob = OverrideBuilder::new(root);
    for pat in excludes {
        if let Err(e) = ob.add(&format!("!{pat}")) {
            eprintln!("neha: ignoring bad exclude pattern {pat:?}: {e}");
        }
    }
    let overrides = ob.build().ok();

    let bases: Vec<PathBuf> = if includes.is_empty() {
        vec![root.to_path_buf()]
    } else {
        includes.iter().map(|i| root.join(i)).collect()
    };

    let mut items = Vec::new();
    for base in bases {
        let mut wb = WalkBuilder::new(&base);
        wb.add_custom_ignore_filename(".codefinderignore");
        wb.add_custom_ignore_filename(".nehaignore");
        wb.hidden(true);
        if let Some(o) = &overrides {
            wb.overrides(o.clone());
        }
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
            let too_big = entry
                .metadata()
                .map(|m| m.len() > MAX_FILE_BYTES)
                .unwrap_or(false);
            if too_big
                || SKIP_EXT.contains(&ext.as_str())
                || is_min_file(&abs)
                || is_generated(&abs)
            {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tests_by_path_component() {
        assert_eq!(classify("tests/foo.rs", "rs"), "tests");
        assert_eq!(classify("src/a/b_test.go", "go"), "tests");
        assert_eq!(classify("src/latest/x.rs", "rs"), "code");
        assert_eq!(classify("src/special.rs", "rs"), "code");
    }

    #[test]
    fn detects_generated_headers() {
        assert!(has_generated_marker(
            "// Code generated by protoc-gen-go. DO NOT EDIT.\npackage x"
        ));
        assert!(has_generated_marker("# @generated by tool\n"));
        assert!(!has_generated_marker(
            "// Code that generated reports\nfn main() {}"
        ));
    }

    #[test]
    fn excludes_and_generated_are_skipped() {
        let dir = std::env::temp_dir().join(format!("neha-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("scraped")).unwrap();
        std::fs::create_dir_all(dir.join("testdata")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() {}").unwrap();
        std::fs::write(dir.join("src/b.pb.go"), "package b").unwrap();
        std::fs::write(
            dir.join("src/c.ts"),
            "// Code generated by x. DO NOT EDIT.\n",
        )
        .unwrap();
        std::fs::write(dir.join("scraped/p.json"), "{}").unwrap();
        std::fs::write(dir.join("testdata/t.rs"), "fn t() {}").unwrap();
        let got: Vec<String> = walk(&dir, &[], &["scraped/".to_string()])
            .into_iter()
            .map(|f| f.rel)
            .collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, vec!["src/a.rs".to_string()]);
    }
}
