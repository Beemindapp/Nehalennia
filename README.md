# Nehalennia

A local, language-agnostic semantic code locator. Ask "where is the code that does X"
in plain language and get back ranked `file:line` pointers into your own files. It
finds locations, it never returns code, and nothing leaves the machine.

Named after Nehalennia, a Germanic goddess worshipped by North Sea seafarers and
merchants, who watched over travelers and brought them safely to their destination.
This tool does the small version of that: it guides you to where the code lives.

## Quick start

```
git clone https://github.com/Beemindapp/Nehalennia.git && cd Nehalennia
cargo build --release                      # binary at target/release/neha
./target/release/neha models pull granite-embed --models-root ./models
./target/release/neha init --models-root ./models
# add a [[projects]] entry to ~/.config/nehalennia/config.toml (see Configure)
./target/release/neha index my-app
./target/release/neha search "where do we validate the auth token" --project my-app
```

That is the whole loop: build, pull a model, register a project, index, ask. The
sections below explain each step and how to hand it to a coding agent.

## What it is, and what it is not

It is a finder. A query returns ranked pointers (`path:start-end`). You, or a coding
agent over MCP, open the pointed-at file and read the real code. Your files are the
only source of truth, so the index never goes stale in content.

It is not a code store and never returns code as the answer. For ranking it keeps a
small text snippet per chunk and a local full-text index; those are ranking aids, not
the product, and they stay on disk on your machine.

It is not a framework. It does one thing.

## Pointers, not pasted text

Many retrieval tools chunk your files, embed the chunks, and at query time hand back the
chunk text itself as the answer. The caller then works from a copy that may already be
out of date or cut off mid-function.

Nehalennia does not do that. It chunks and embeds only to build an index of where
things are. A query returns locations, not text, and the caller opens the current file
and reads the real code. The chunk text is used only to rank candidates internally.

So the honest label is a semantic locator, "grep by meaning". It avoids the usual
failure modes of handing out copies: stale snippets served as truth, answers built on a
truncated chunk, and bloated output. The reader always sees the live file.

## Why search by meaning

A question about code is usually about intent: "where do we validate the session
token". Whoever asks often does not know the function is called `check_jwt`. Keyword
search needs that name up front, which is the very thing being looked for.

Nehalennia embeds the query and every chunk into the same vector space, so the intent
finds the implementation even when the words differ. Exact names still matter when you
know them, so it keeps a keyword index (SQLite FTS5) next to the vector index and fuses
both. Meaning narrows the search, keywords confirm.

## A helper, not a replacement

Nehalennia is a supportive tool. It sits next to the search a coding agent already has (grep,
glob, reading files) and helps it get to the right place faster. It does not replace
any of it, and it should not try to.

The intended loop uses both, and two tool calls for one lookup is fine:

1. Ask neha by meaning: "where do we check that a member may see an area".
2. Open the pointed-at files, or grep for the names you just learned, to confirm.

Meaning finds the neighborhood; grep and reading confirm the address. An agent that
knows the exact identifier can skip straight to grep. Nothing here is about one tool
beating the other.

## Opinionated on purpose

Nehalennia makes the choices so you do not have to. One sensible default per decision,
a small config for the few that matter. Less surface, fewer knobs, boring and
predictable.

- KISS. The simplest thing that works. A pure core (chunker, search orchestration,
  four small traits) wrapped by thin, replaceable implementations. No abstraction
  earns its place unless the code needs it today.
- YAGNI. No features for hypothetical futures. When the choice is clever versus
  obvious, it picks obvious.
- Boring technology. An embedded database, an HNSW index, and small models on the CPU.
  Proven, local, single binary. No servers, no network ports, no GPU, no exotic
  infrastructure.
- Local and swappable. Models are configured, never bundled. Nothing is sent anywhere.
  Swapping a model, or the vector backend, is meant to be a small change.

## Why Rust, why these libraries

None of this claims to be the best tool in the abstract. The choices are pragmatic,
not dogmatic.

- Rust, because the product I grew this out of is Rust from frontend to backend, and I
  get more from one language across the whole stack than from picking the theoretically
  ideal tool per component. The design is not Rust-specific; if your stack is Go or
  Python, the same shape maps over cleanly.
- usearch (HNSW) for vectors, because it does incremental insert and delete without
  rebuilding the index, which fits the watch-and-update model. It is one reasonable
  choice, not a verdict. The whole thing could just as well run on SQLite alone (for
  example with sqlite-vec) and be a single file. The vector store sits behind a trait
  precisely so it can be swapped.
- SQLite for metadata and lexical (FTS5) search, because it is a boring, embedded,
  single-file database that every platform already has.
- ONNX via ort + tokenizers, because it runs the models locally on the CPU with no
  service to stand up.

The store and the models both sit behind small traits, so "we picked X" is never a
life sentence.

## How it works

```
index:   walk (respect .gitignore) -> chunk by function (language-agnostic)
         -> embed (ONNX, local) -> store vector + file:line, never the code
search:  embed query + FTS5 lexical -> fuse (RRF) -> cross-encoder rerank
         -> ranked pointers:  path:start-end  symbol  score
```

- Metadata in SQLite, vectors in a usearch HNSW index, joined by an integer key.
- Chunking is language-agnostic: no parser, no per-language grammar. It cuts on
  top-level boundaries, which lands at roughly function granularity in any language,
  and carries the enclosing header into split sub-chunks so context is not lost.
- Retrieval is hybrid: semantic (vectors) plus lexical (FTS5), fused by Reciprocal
  Rank Fusion, then reordered by a cross-encoder. Vectors find what grep cannot;
  lexical nails exact identifiers; the reranker picks winners.
- Everything runs locally on the CPU.

## Install

Requires stable Rust 1.89 or newer (edition 2024). `rust-toolchain.toml` pins the
stable channel, so `rustup` picks it up on its own.

```
git clone https://github.com/Beemindapp/Nehalennia.git && cd Nehalennia
cargo build --release
# binary at target/release/neha
```

The first build downloads the ONNX Runtime binary once (network needed once). The build
is capped at 4 parallel jobs in `.cargo/config.toml` so it never takes over the machine;
raise it there if you have cores to spare.

Two build knobs matter on older distros:

- usearch's SIMD kernels (`numkong`) need a C compiler that knows the `avx512fp16`
  target attribute, so **gcc 12+ or clang 15+**. Ubuntu 22.04's default gcc 11 stops with
  `attribute 'avx512fp16' argument 'target' is unknown`; build with
  `CC=gcc-12 CXX=g++-12`.
- To link an ONNX Runtime that is already installed instead of downloading a static one,
  point the build at its `lib` directory and ask for dynamic linking:

  ```
  ORT_LIB_LOCATION=/opt/nehalennia/onnxruntime/lib ORT_PREFER_DYNAMIC_LINK=1 cargo build --release
  ```

  `libonnxruntime.so.1` is then resolved at run time (an `ld.so.conf.d` entry or
  `LD_LIBRARY_PATH` for the service).

## Models

The repo ships no weights. Pull the recommended ones locally:

```
neha models pull granite-embed --models-root ./models
neha models pull jina-rerank   --models-root ./models
```

| Role | Model | Dim | Size (int8) | License |
| --- | --- | --- | --- | --- |
| Embedding | granite-embedding-small-english-r2 | 384 | ~50 MB | Apache-2.0 |
| Reranker | jina-reranker-v2-base-multilingual | - | ~280 MB | CC-BY-NC-4.0 |

The reranker is optional and non-commercial (CC-BY-NC): fine for personal and
non-commercial use with attribution. For commercial use, drop it (search still works
via fusion) or swap in a permissive one such as bge-reranker-v2-m3 (Apache-2.0). The
embedder is Apache-2.0. Any ONNX embedder or reranker works behind the traits.

## Configure

```
neha init --models-root ./models     # writes ~/.config/nehalennia/config.toml
```

Register projects in that file:

```toml
[models]
embed_dir = "/abs/path/models/granite-embedding-small-r2"
embed_variant = "quantized"          # or "fp32"
rerank_dir = "/abs/path/models/jina-reranker-v2"   # optional
threads = 2                          # ONNX intra-op threads

[[projects]]
name = "my-app"
root = "/abs/path/to/repo"           # pointers are stored relative to this
include = ["src", "server"]
```

## Use

```
neha index my-app                    # index (or pass --root/--include ad hoc)

neha search "where do we validate the auth token" --project my-app -k 8
neha search "..." --project my-app --usecase tests   # code | tests | config | docs
neha search "..." --project my-app --no-rerank       # fusion only, skip reranker
neha search "..." --project my-app --json            # machine-readable

neha watch my-app                    # keep the index fresh in the background
neha stats --project my-app
neha compact my-app                  # rebuild the vector index from stored chunks
```

Output is ripgrep-shaped, agent-parseable and clickable:

```
0.94  src/auth/session.rs:42-70  pub fn verify_token(...)
```

Paths are relative to the project root, so they match what your editor and agent see.

All commands at a glance (`neha <command> --help` for the flags):

| Command | What it does |
| --- | --- |
| `init` | write a starter config pointing at your models |
| `models pull <name>` | download a recommended model (`granite-embed`, `jina-rerank`) |
| `index <project>` | build or update a project's index (only changed files re-embed) |
| `search "<query>"` | ranked `path:start-end` pointers |
| `watch <project>` | keep one index fresh while you work |
| `stats` | what is indexed, per project |
| `compact <project>` | rebuild the vector index from stored chunks |
| `daemon` | one shared warm process for every MCP client (recommended) |
| `connect` | thin stdio shim to the daemon; this is what an agent launches |
| `serve` | warm MCP server bound to one client's stdio |
| `mcp` | stateless MCP server, loads from disk per search |

## MCP (for coding agents)

Nehalennia speaks MCP over stdio and exposes one tool, `search_code`. It takes
`query`, `project`, optional `k` and `usecase`, and returns a ranked list of
`path:line` pointers as text. The agent then opens the pointed-at file. The first line
names the project and its absolute root, so the agent can resolve the relative paths:

```
project: my-app  root: /abs/path/to/repo
0.94  src/auth/session.rs:42-70  pub fn verify_token(...)
```

### Shared daemon (recommended)

An MCP-over-stdio server is spawned once per client, so pointing every editor
session at `neha serve` loads a full warm index (~2 GB) per session — N sessions,
N copies. Instead, run one shared daemon and connect thin shims to it:

- `neha daemon` — one long-lived process holds the models + every project index
  and listens on a local Unix socket (`~/.local/share/nehalennia/neha.sock`, the same
  path for every caller, no network port). Watches files and stays fresh. It reads
  `config.toml` once at start: after adding a project, restart it (`pkill -f 'neha daemon'`;
  the next `neha connect` starts a fresh one).
  Exactly one daemon runs per data dir: it holds an exclusive lock on
  `~/.local/share/nehalennia/neha.lock`, so a second start exits with a note instead of
  fighting over the same files. `neha index` while the daemon is up forwards the request
  to it and the daemon answers with what it reindexed.
- `neha connect` — a featherweight stdio shim that loads no models; it forwards the
  MCP byte stream to the daemon and pipes replies back. If the daemon isn't up it
  spawns one (detached) and waits.

So N sessions cost N trivial shims + ONE warm index, not N × 2 GB. Point the client at
`connect`:

```json
{
  "mcpServers": {
    "nehalennia": { "command": "/abs/path/to/neha", "args": ["connect"], "alwaysLoad": true }
  }
}
```

Both Claude Code and Pi hide MCP tools from the model by default (Claude Code defers them
behind tool search; Pi's default exposure is `codemode`). A hidden tool cannot be picked
at the moment the agent decides how to search, so make neha visible:

- Claude Code: `"alwaysLoad": true` on the server entry, as above. neha also marks
  `search_code` with `_meta["anthropic/alwaysLoad"]` and sends server `instructions`, so it
  stays findable even if you leave this out.
- Pi (1.0+, native MCP): in `~/.pi/agent/mcp.json`, add `"exposure": "direct"` to the entry.
  See [integrations/other-harnesses.md](integrations/other-harnesses.md).

Run the daemon as a user service so it is always up:

```ini
# ~/.config/systemd/user/neha-daemon.service
[Unit]
Description=Nehalennia shared semantic-search daemon
After=default.target
[Service]
ExecStart=/abs/path/to/neha daemon
Restart=on-failure
Nice=10
[Install]
WantedBy=default.target
```

```
systemctl --user enable --now neha-daemon
```

### Single-process alternatives

- `neha serve` — warm, but bound to this process's stdio: one full index per caller.
  Fine for a single client; use `daemon`+`connect` for many.
- `neha mcp` — stateless. Loads models once per process (lazily), opens each project
  index from disk per search. No warm index, no watcher.

## Getting agents to reach for neha

neha is an MCP server that works alongside your agent's built-in search, not instead of
it. The game is steering: getting the agent to reach for `search_code` on its own when it
is looking for something by meaning, while grep stays fully available. There is no single
switch that guarantees it, so I ship a dial instead. Pick a level; each one stacks on the
ones below it. Level 3 is where I stop: it reminds the agent that neha exists without
taking grep away. Level 4 exists for experiments, not as the goal.

| Level | What happens | Install | `NEHA_PREFER_MODE` |
|-------|--------------|---------|--------------------|
| 0 | Registered; the agent chooses freely | the MCP server entry (`connect`) | n/a |
| 1 | Soft nudge in the rules file | + `CLAUDE.snippet.md` into your `CLAUDE.md` | n/a |
| 2 | Steering tool description | nothing; built in, tune via `[mcp]` | n/a |
| 3 | Reminder fires on meaning-like greps | + the hook, wired in `settings.json` | `nudge` |
| 4 | Meaning-like greps are blocked, redirected to neha | + the same hook | `block` |

Levels 0 to 2 are soft: the model can ignore them. Levels 3 and 4 are enforced by a
Claude Code hook. Everything for levels 3 and 4 lives in `integrations/claude-code/`
(the hook `prefer-neha.py`, the `settings.json` snippet, and the `CLAUDE.md` snippet).
Set the mode with an environment variable; the default is `nudge`:

```
export NEHA_PREFER_MODE=block   # off | nudge | block
```

### Two server-side knobs (config.toml)

Both live under an optional `[mcp]` table and apply to every transport:

```toml
[mcp]
default_project = "my-app"   # search_code uses this when the agent omits `project`
tool_description = ""         # override the built-in steering description
```

`default_project` is the highest-leverage setting here. Without it, a `search_code` call
that omits `project` fails, and that failure is the top reason an agent abandons neha and
falls back to grep. With it set (or with exactly one project registered), neha also drops
`project` from the tool's required arguments, so the agent can call it with just a query.

### Honest limits

- The daemon reads config once at startup. After you edit `[mcp]`, restart it: `pkill -f
  'neha daemon'` (the next `connect` respawns it), or restart your systemd user service.
- The hook only sees the `Grep` tool. A `grep` or `rg` run through `Bash` is not
  intercepted. Level 4 is a strong nudge, not a sandbox.
- Blunt alternative to the hook: deny or ask on `Grep` in permissions (`"permissions": {
  "ask": ["Grep"] }`). That forces the issue but also blocks legitimate symbol greps, so I
  do not recommend it. Meaning-search and grep are complements, not rivals.

For Pi, Cursor, Windsurf, Cline, Zed, and any other MCP client, see
[integrations/other-harnesses.md](integrations/other-harnesses.md). Levels 1 and 2 port
everywhere; the shipped hook for level 3 is Claude Code only, though Pi's `tool_call`
extension event could host the same nudge.

## Freshness and trust

- Incremental: `neha index` hashes each file (blake3) and re-embeds only what changed,
  pruning chunks for files that vanished.
- `neha daemon`, `neha serve` and `neha watch` re-index settled edits (debounced ~2s):
  a new file is indexed within seconds and a deleted one is pruned, and the index on
  disk is saved after every update.
- A result whose file changed since indexing comes back flagged `[STALE]`, so an agent
  knows a pointer may be off and can confirm it.
- The index records the model and parameters it was built with, and refuses to run on
  a mismatch rather than return garbage. Use `neha compact` to rebuild after long
  churn.

## What gets indexed

`.gitignore` is honored by default. Add excludes without touching the repo with
`exclude = ["scraped/", "*.snap"]` (gitignore-style globs) on a `[[projects]]` entry, or
drop a `.nehaignore` (same syntax; the older `.codefinderignore` still works) into the
tree. Built-in skips: `third_party/ vendor/ node_modules/ target/ dist/ build/ testdata/
.git/`, lockfiles, minified files, binaries, files over 1 MB, and generated code (files
whose header says `Code generated ... DO NOT EDIT` or `@generated`, plus `*.pb.go`,
`*_pb2.py`). Generated code is skipped so a search lands on the source it came from.
Non-UTF-8 files are skipped, which keeps it language-agnostic while avoiding binaries.

## Resource use

Inference is deliberately throttled: ONNX threads default to 2, batches are small,
sequence length is capped. Indexing a few hundred files peaks around 2 GB RAM and
about 2 cores. A warm search through the daemon takes about 1.5 s with the
reranker (top 16 candidates) and about 0.5 s without it, measured on a 1,300-file
project on a 16-thread server CPU. It opens no network ports and uses the CPU only;
there is no GPU path, and it does not need one for models this small. Do not run a full `cargo build` and an
index at the same time on a laptop; either alone is gentle, together they can saturate
the machine.

## Layout

```
neh-core    pure logic: chunker, types, search orchestration, the four traits
neh-embed   ONNX Embedder + Reranker (ort + tokenizers)
neh-store   SQLite metadata (+FTS5) + usearch vectors, kept in lockstep
neh-cli     the `neha` binary (index/search/watch, the MCP stdio loop,
            the shared `daemon`, and the thin `connect` shim)
```

The four traits (Embedder, Reranker, VectorStore, MetaStore) are the seam. The core
knows nothing about a concrete model or store, which is what makes both swappable.

The stdio MCP loop (`serve_loop`) is generic over any reader/writer, so the same
JSON-RPC handler serves both a process's stdin/stdout and each `daemon` socket
connection against one shared warm state.

## License

Code is dual-licensed under MIT or Apache-2.0, at your option. Model weights are
downloaded separately and carry their own licenses (see the table above).

## Status: beta (v0.2.1)

I built this for my own stack and have only run it on my own machine so far, so treat the
platform and performance notes as unverified elsewhere. If you hit a rough edge or a
portability problem, [open an issue](https://github.com/Beemindapp/Nehalennia/issues).
I want the reports. What changed in each version is in [CHANGELOG.md](CHANGELOG.md).

Versioning: `0.MINOR.PATCH` while it is beta. A meaningful update or a big fix bumps the
minor (0.1.0, then 0.2.0, and so on); a small patch bumps the last digit. The `0.` major
stays until I ship a stable 1.0.