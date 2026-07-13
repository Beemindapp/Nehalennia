# Changelog

Versioning is `0.MINOR.PATCH` while in beta: a meaningful update or a big fix bumps the
minor, a small fix bumps the patch. The `0.` major stays until a stable 1.0.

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
