# neha in Claude Code

A step-by-step walkthrough for wiring neha into Claude Code, from just registering it
(level 0) up to enforcing it on grep (level 4). Do only as many steps as the enforcement
level you want from the [main README](../../README.md#making-neha-your-default-code-search).

Everything below uses an absolute path to the `neha` binary. Replace
`/ABS/PATH/TO/neha` with your real path (`nehalennia/target/release/neha`).

## Prerequisites

neha is built and at least one project is indexed:

```
cd nehalennia
cargo build --release
neha init --models-root ./models
neha models pull granite-embed --models-root ./models
# register a project in config.toml, then:
neha index my-app
```

See the main README for the details of `init`, models, and `index`.

## Step 1 — Register the MCP server (level 0)

Point Claude Code at the `connect` shim (one shared warm daemon, one cheap shim per
session):

```
claude mcp add nehalennia -- /ABS/PATH/TO/neha connect
```

Or add it to your MCP config by hand:

```json
{
  "mcpServers": {
    "nehalennia": { "command": "/ABS/PATH/TO/neha", "args": ["connect"] }
  }
}
```

Restart Claude Code, then run `/mcp` and confirm `nehalennia` is listed. At this level the
agent can call `search_code`, but it decides when to.

## Step 2 — Set a default project

So the agent can call `search_code` without knowing your project name. In `config.toml`:

```toml
[mcp]
default_project = "my-app"
```

If a daemon is already running, restart it so it re-reads the config: `pkill -f 'neha
daemon'` (the next call respawns it). This one setting fixes the most common reason an
agent gives up on neha: a call that omits `project` used to fail.

## Step 3 — Add the nudge to CLAUDE.md (level 1)

Append the two lines from `CLAUDE.snippet.md` to your instructions file, global for every
project or local for one:

```
cat integrations/claude-code/CLAUDE.snippet.md >> ~/.claude/CLAUDE.md   # global
cat integrations/claude-code/CLAUDE.snippet.md >> ./CLAUDE.md           # this project
```

## Step 4 — Wire the hook (levels 3 and 4)

Make the hook executable:

```
chmod +x /ABS/PATH/TO/nehalennia/integrations/claude-code/prefer-neha.py
```

Merge the `hooks` block from `settings.snippet.json` into your settings
(`.claude/settings.json` for this project, or `~/.claude/settings.json` for all), setting
`command` to the absolute path of `prefer-neha.py`:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Grep",
        "hooks": [
          { "type": "command", "command": "/ABS/PATH/TO/nehalennia/integrations/claude-code/prefer-neha.py" }
        ]
      }
    ]
  }
}
```

## Step 5 — Choose the mode

The hook reads `NEHA_PREFER_MODE` (`off` | `nudge` | `block`), defaulting to `nudge`. Set
it in the shell that launches Claude Code, and add it to your shell profile to make it
stick:

```
export NEHA_PREFER_MODE=block
```

- `off` disables the hook.
- `nudge` (default) lets grep run but injects a reminder to prefer `search_code`.
- `block` denies meaning-like greps and redirects the agent to `search_code`. Real symbol
  or regex greps pass through untouched.

## Step 6 — Test it

Restart Claude Code so it picks up the server and the hook. Two checks:

1. The tool is live: run `/mcp`, or ask the agent to "search_code for where we validate
   the session token".

2. The hook behaves. Run it directly with a meaning-like pattern:

   ```
   echo '{"tool_name":"Grep","tool_input":{"pattern":"where do we validate the session token"}}' \
     | NEHA_PREFER_MODE=block ./prefer-neha.py
   ```

   Expected output, a deny that redirects to `search_code`:

   ```json
   {"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": "This looks like a search by meaning, so it was routed to neha. ..."}}
   ```

   And a real symbol passes through:

   ```
   echo '{"tool_name":"Grep","tool_input":{"pattern":"check_jwt"}}' \
     | NEHA_PREFER_MODE=block ./prefer-neha.py
   ```

   ```json
   {"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "defer"}}
   ```

## Limits, so you are not surprised

- The hook only sees the `Grep` tool. A `grep` or `rg` run through `Bash` is not
  intercepted. Level 4 is a strong nudge, not a sandbox.
- The daemon reads `config.toml` once at startup. After editing `[mcp]`, restart it.
- The block heuristic is deliberately simple: a multi-word pattern with no regex
  metacharacter counts as "meaning-like". If it ever misfires, the deny message tells the
  agent how to rephrase, or switch to `nudge`.
