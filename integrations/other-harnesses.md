# neha with other coding agents

neha is a plain MCP server over stdio, so any MCP-capable client can use it. Point the
client at the `connect` shim (one shared warm daemon, N cheap shims):

```
command: /abs/path/to/neha
args:    ["connect"]
```

Of the enforcement levers in the main README, only the first two travel to other
harnesses:

- **Level 1 (rules-file nudge)** works everywhere. Every agent has a project rules file;
  paste the two lines from `claude-code/CLAUDE.snippet.md` into it.
- **Level 2 (steering tool description)** works everywhere. It is server-side, baked into
  neha, so nothing to install. Set `[mcp] tool_description` in `config.toml` to tune it.
- **Levels 3 and 4 (hook / permission)** are Claude Code only. No other harness exposes a
  pre-tool-call hook or a per-tool permission gate, so elsewhere you get levels 0 to 2:
  registration, the rules nudge, and the steering description. That is enough to have the
  agent reach for neha most of the time; it just is not enforced.

## Per-client pointers

- **Cursor** — MCP in `.cursor/mcp.json`; the nudge in `.cursorrules` (or Project Rules).
- **Windsurf** — MCP in `mcp_config.json`; the nudge in `.windsurfrules`.
- **Cline / Roo Code** — MCP in the extension's MCP settings JSON; the nudge in the custom
  instructions / rules field.
- **Zed** — MCP under `context_servers` in `settings.json`; the nudge in the assistant
  rules.
- **Any MCP client** — register the `connect` command above; add the rules nudge if the
  client supports a system prompt or rules file.

Set `default_project` in `config.toml` regardless of harness. Without it, a `search_code`
call that omits `project` fails, and that failure is the most common reason an agent gives
up and falls back to its built-in search.
