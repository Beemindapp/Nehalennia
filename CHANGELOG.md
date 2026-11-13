# Changelog

Versioning is `0.MINOR.PATCH` while in beta: a meaningful update or a big fix bumps the
minor, a small fix bumps the patch. The `0.` major stays until a stable 1.0.

## 0.2.1

Small update: neha as a helper next to grep, a leaner index, clearer errors.

### Added
- `exclude = [...]` (gitignore-style globs) on `[[projects]]`, so excludes need no file in
  the repo. `.nehaignore` is read as well as `.codefinderignore`.
- Generated code is skipped by default (`Code generated ... DO NOT EDIT`, `@generated`,
  `*.pb.go`, `*_pb2.py`, ...), as are `testdata/` and files over 1 MB.
- MCP server `instructions`, tool annotations (read-only), and
  `_meta["anthropic/alwaysLoad"]` so Claude Code shows `search_code` without a tool search.
- Docs: Pi setup (`"exposure": "direct"`), `alwaysLoad` for Claude Code, and a README
  section "A helper, not a replacement".

### Changed
- Tool description, `CLAUDE.md` snippet and hook nudge now say: use neha alongside grep,
  calling both is normal. Level 3 (nudge) is the recommended stopping point.
- Search results start with a `project: <name>  root: <abs path>` line.
- Search with the reranker is about 4x faster when warm (about 7 s down to 1.6 s on a
  1,300-file project): the reranker sees the top 16 candidates (was 32), each cut to 256
  tokens (was 512). Ranking quality on spot checks is unchanged.
- Fusion-only scores (no reranker) are scaled to 0..1.
- `usecase` test detection matches path components (`tests/foo.rs` is a test,
  `latest/x.rs` is not).

### Fixed
- An unknown or unindexed project returns a clear error instead of an empty "No results"
  (and no longer creates an empty index directory).
- Tool failures come back as MCP `isError` results the model can read, not protocol errors.
- `k` is clamped to 1..=32.
- A missing project root no longer prunes the whole index.
- A file that becomes empty or unreadable now has its old chunks pruned.
- `neha watch` checks the model fingerprint like `index` and `search`.
- The daemon skips a project with a fingerprint mismatch instead of failing for all.
- `neha init` refuses to overwrite an existing config.

## 0.2.0

Coding-agent integration: make neha reliable to reach for as the default code search.

### Added
- `[mcp]` config table in `config.toml` with `default_project` and `tool_description`.
- `search_code` now resolves the project when the caller omits it: explicit argument,
  then `default_project`, then the sole registered project. When a default exists,
  `project` is dropped from the tool's required arguments, so an agent can call with just
  a query.
- `integrations/claude-code/`: a `PreToolUse` hook (`prefer-neha.py`) with an
  `off | nudge | block` mode, a `settings.json` snippet, a `CLAUDE.md` snippet, and a
  step-by-step install guide.
- `integrations/other-harnesses.md`: pointers for Cursor, Windsurf, Cline, Zed, and any
  MCP client.
- README section "Making neha your default code search" with an enforcement-level dial.

### Changed
- The built-in `search_code` description now steers: prefer it over grep when the exact
  identifier is not already known.

## 0.1.0

Initial public beta.

### Added
- Local semantic code locator: returns ranked `file:line` pointers, never code, nothing
  leaves the machine.
- Hybrid retrieval: vectors (usearch HNSW) plus lexical (SQLite FTS5), fused by RRF, then
  reranked by a cross-encoder.
- Language-agnostic chunking, incremental indexing (blake3), `watch`, `compact`, stats.
- MCP over stdio exposing `search_code`, with `mcp`, `serve`, and a shared `daemon` plus a
  thin `connect` shim.
