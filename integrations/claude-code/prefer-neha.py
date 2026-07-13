#!/usr/bin/env python3
import json
import os
import sys

MODE = os.environ.get("NEHA_PREFER_MODE", "nudge").lower()
META = set("[](){}.*+?|^$\\/")

NUDGE = (
    "This grep pattern reads like a natural-language query. neha's search_code MCP tool "
    "searches by meaning and returns ranked file:line pointers; prefer it when you do not "
    "already know the exact identifier or file."
)
DENY = (
    "This looks like a search by meaning, so it was routed to neha. Call the search_code "
    "MCP tool instead. If you genuinely need a literal grep, re-run with a regex or a known "
    "symbol: a pattern with no spaces, or one containing a regex metacharacter."
)


def emit(decision, reason=None, context=None):
    out = {"hookEventName": "PreToolUse", "permissionDecision": decision}
    if reason:
        out["permissionDecisionReason"] = reason
    if context:
        out["additionalContext"] = context
    print(json.dumps({"hookSpecificOutput": out}))
    sys.exit(0)


def main():
    if MODE == "off":
        emit("defer")
    try:
        data = json.load(sys.stdin)
    except Exception:
        emit("defer")
    if data.get("tool_name") != "Grep":
        emit("defer")
    pattern = (data.get("tool_input") or {}).get("pattern", "") or ""
    semantic = " " in pattern.strip() and not (set(pattern) & META)
    if not semantic:
        emit("defer")
    if MODE == "block":
        emit("deny", reason=DENY)
    emit("allow", context=NUDGE)


main()
