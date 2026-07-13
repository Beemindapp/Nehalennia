use crate::types::Chunk;

#[derive(Debug, Clone)]
pub struct ChunkConfig {
    pub target_lines: usize,
    pub max_lines: usize,
    pub overlap: usize,
    pub min_lines: usize,
    pub symbol_max: usize,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            target_lines: 40,
            max_lines: 60,
            overlap: 4,
            min_lines: 5,
            symbol_max: 120,
        }
    }
}

fn is_boundary(line: &str) -> bool {
    let mut chars = line.chars();
    match chars.next() {
        None => false,
        Some(c) if c.is_whitespace() => false,
        Some(c) => !matches!(c, '}' | ')' | ']' | '{' | ',' | ';' | ':' | '.' | '>'),
    }
}

pub fn chunk(text: &str, cfg: &ChunkConfig) -> Vec<Chunk> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.iter().all(|l| l.trim().is_empty()) {
        return Vec::new();
    }

    let mut units: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    let mut seen_boundary = false;
    for (i, line) in lines.iter().enumerate() {
        if is_boundary(line) {
            if seen_boundary {
                units.push((start, i - 1));
                start = i;
            } else {
                if i > 0 {
                    units.push((start, i - 1));
                }
                start = i;
                seen_boundary = true;
            }
        }
    }
    units.push((start, lines.len() - 1));

    let header_of = |s: usize, e: usize| -> String {
        lines[s..=e]
            .iter()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim().chars().take(cfg.symbol_max).collect::<String>())
            .unwrap_or_default()
    };

    let mut split: Vec<(usize, usize, Option<String>)> = Vec::new();
    for (s, e) in units {
        let span = e - s + 1;
        if span <= cfg.max_lines {
            split.push((s, e, None));
            continue;
        }
        let header = header_of(s, e);
        let step = cfg.target_lines.saturating_sub(cfg.overlap).max(1);
        let mut ws = s;
        loop {
            let mut we = (ws + cfg.target_lines - 1).min(e);
            if e - we < cfg.min_lines {
                we = e;
            }
            let breadcrumb = if ws == s { None } else { Some(header.clone()) };
            split.push((ws, we, breadcrumb));
            if we == e {
                break;
            }
            ws += step;
        }
    }

    let mut merged: Vec<(usize, usize, Option<String>)> = Vec::new();
    for (s, e, bc) in split {
        let span = e - s + 1;
        if span < cfg.min_lines
            && let Some(last) = merged.last_mut()
        {
            last.1 = e;
            continue;
        }
        merged.push((s, e, bc));
    }
    if merged.len() >= 2 {
        let (fs, fe, _) = merged[0];
        if fe - fs + 1 < cfg.min_lines {
            merged[1].0 = fs;
            merged.remove(0);
        }
    }

    merged
        .into_iter()
        .map(|(s, e, bc)| {
            let body = lines[s..=e].join("\n");
            let (symbol, block) = match bc {
                Some(h) => (h.clone(), format!("{h}\n{body}")),
                None => (header_of(s, e), body),
            };
            Chunk {
                symbol,
                start_line: (s + 1) as u32,
                end_line: (e + 1) as u32,
                block,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_blank() {
        assert!(chunk("", &ChunkConfig::default()).is_empty());
        assert!(chunk("\n\n  \n", &ChunkConfig::default()).is_empty());
    }

    #[test]
    fn two_functions_split_with_correct_spans() {
        let src =
            "fn alpha() {\n    let x = 1;\n    x\n}\n\nfn beta() {\n    let y = 2;\n    y\n}\n";
        let cfg = ChunkConfig {
            min_lines: 1,
            ..Default::default()
        };
        let chunks = chunk(src, &cfg);
        assert_eq!(chunks.len(), 2, "expected one chunk per top-level fn");
        assert_eq!(chunks[0].symbol, "fn alpha() {");
        assert_eq!(chunks[0].start_line, 1);
        assert_eq!(chunks[1].symbol, "fn beta() {");
        assert_eq!(chunks[1].start_line, 6);
        assert!(chunks[0].block.contains('}'));
    }

    #[test]
    fn lone_closing_brace_does_not_split() {
        let src = "def a():\n    return 1\n\ndef b():\n    return 2\n";
        let cfg = ChunkConfig {
            min_lines: 1,
            ..Default::default()
        };
        let chunks = chunk(src, &cfg);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].symbol, "def a():");
        assert_eq!(chunks[1].symbol, "def b():");
    }

    #[test]
    fn oversized_unit_is_window_split() {
        let mut body = String::from("fn big() {\n");
        for i in 0..200 {
            body.push_str(&format!("    let v{i} = {i};\n"));
        }
        body.push_str("}\n");
        let chunks = chunk(&body, &ChunkConfig::default());
        assert!(chunks.len() > 1, "a 200-line fn should split into windows");
        assert!(chunks[1].start_line <= chunks[0].end_line);
        assert_eq!(chunks[1].symbol, "fn big() {");
        assert!(chunks[1].block.starts_with("fn big() {\n"));
        assert!(chunks.iter().all(|c| c.end_line - c.start_line + 1 >= 5));
    }

    #[test]
    fn tiny_units_merge() {
        let src = "a\nb\nfn real() {\n    work();\n    work();\n    work();\n    work();\n    work();\n}\n";
        let chunks = chunk(src, &ChunkConfig::default());
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].start_line, 1);
    }
}
