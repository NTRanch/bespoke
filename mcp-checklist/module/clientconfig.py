#!/usr/bin/env python3
"""Client-config generator app (adapter route): derive a client's
.mcp.json entry from the repo's agent card alone — the card's
invocation facts (command + args) are sufficient to wire the server.
Prints the generated config as canonical JSON.
"""
import json
import os
import sys


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else "."
    with open(os.path.join(root, ".well-known", "agent-card.json"), encoding="utf-8") as f:
        card = json.load(f)
    invocation = None
    for ext in card.get("capabilities", {}).get("extensions", []):
        params = ext.get("params", {})
        if "invocation" in params:
            invocation = params["invocation"]
            break
    if invocation is None:
        print("card carries no invocation facts", file=sys.stderr)
        sys.exit(1)
    key = card["name"].lower()
    config = {"mcpServers": {key: {
        "command": invocation["command"],
        "args": invocation.get("args", []),
    }}}
    print(json.dumps(config, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
