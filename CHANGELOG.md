# Changelog

Versioning is `0.MINOR.PATCH` while in beta: a meaningful update or a big fix bumps the
minor, a small fix bumps the patch. The `0.` major stays until a stable 1.0.

## 0.2.5

Small fix: parallel searches wait their turn instead of failing.

### Fixed
- A daemon search held the project lock while it embedded the query and reranked, about
  a second each. Twenty agents searching at once queued on that lock and the last five
  failed with "index busy for 20s". The lock now covers only the vector and text lookup;
  embedding and reranking run outside it. Load test on the beemind index: 20 and 40
  parallel searches, all answered (was 15 of 20).

### Added
- `churn_real_index` (ignored) runs 200,000 adds and removes on a copy of a real
  index: `NEH_CHURN_INDEX=<copy> NEH_CHURN_DIM=384 cargo test -p neh-store --release
  -- --ignored`. On the beemind index it finishes in about 4 minutes.

## 0.2.4

Big fix: the real reason searches kept answering "index busy (reindex stuck?)".

### Fixed
- usearch 2.25 leaves a tombstone in its key lookup table for every removed vector and
  only clears them when the index is loaded. A daemon that ran for days filled the table
  until no empty slot was left; the next `remove` then probed forever while holding the
  project lock, and every search timed out after 20 s until a restart. The vector store
  now rebuilds itself in memory (save to buffer, load into a fresh index) after
  `max(64, size / 8)` removals, so the table never fills. A churn test that used to
  hang now passes in about a second.
  The 0.2.3 "loser burning a core" was most likely this same loop.
- The daemon commits each file under its own short lock instead of the whole pass under
  one, so searches run between commits of a large reindex. Commit, prune and save errors
  are logged instead of dropped.

## 0.2.3

Small fix: one wedged daemon can no longer take every search down with it.

### Fixed
- One daemon per data dir, enforced with an exclusive lock on
  `~/.local/share/nehalennia/neha.lock`. Checking "is the socket connectable" was not
  atomic: two starters could unlink each other's socket, both open the same index files,
  and the loser could sit holding the project lock while burning a core — every client
  saw "neha is not available" until someone killed it by hand.
- A search waits at most 20 s for the index lock and then answers
  "index busy (reindex stuck?); try again" instead of hanging until the client's own
  timeout. A search that waited more than 5 s logs a warning.
- SQLite opens with `busy_timeout` (10 s), so a second writer waits instead of failing.
- `neha index`, `neha watch` and `neha compact` take the same lock. With the daemon up,
  `neha index` asks the daemon to reindex over the socket (new `reindex` request)
  instead of opening a second writer on the same files.
- The watcher runs at most one reindex per project at a time (an on-demand reindex and an
  fs event no longer overlap) and logs each pass with its cost:
  `[serve] <project> updated: N files, M pruned in Tms (K checked)`, so a stuck pass is
  visible in the journal.

### Changed
- MSRV is 1.89 (`File::try_lock`).

## 0.2.2

Small fix.

### Fixed
- The daemon socket is always `~/.local/share/nehalennia/neha.sock`. It used to follow
  `$XDG_RUNTIME_DIR`, so terminal sessions and services each started their own daemon,
  and one of them could keep an old project list.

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
