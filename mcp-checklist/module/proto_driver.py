#!/usr/bin/env python3
"""Protocol proof driver: two sessions against a stdio MCP server.

Usage: proto_driver.py <bin> <serve-arg|-> <section> <apps-uri|-> <probe-tool|->

Session A: no extension negotiation. Session B: negotiates the
io.modelcontextprotocol/ui extension. Asserts the era guard forwards
extension methods, tool text results are byte-identical across
sessions (structural degradation), and — where the repo carries an
Apps surface (apps-uri given) — that the surface reads under
negotiation and is advertised in discover. Where a read-only probe
tool is named, its text result is compared byte-for-byte across
sessions. Sections: protocol, instructions, all.
"""
import json
import subprocess
import sys

BIN = sys.argv[1]
ARGS = [] if sys.argv[2] == "-" else [sys.argv[2]]
SECTION = sys.argv[3] if len(sys.argv) > 3 else "all"
APPS_URI = sys.argv[4] if len(sys.argv) > 4 and sys.argv[4] != "-" else None
PROBE_TOOL = sys.argv[5] if len(sys.argv) > 5 and sys.argv[5] != "-" else None


def run_session(negotiate: bool):
    proc = subprocess.Popen(
        [BIN] + ARGS, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, text=True)
    counter = [0]

    def call(method, params=None):
        counter[0] += 1
        frame = {"jsonrpc": "2.0", "id": counter[0], "method": method}
        if params is not None:
            frame["params"] = params
        proc.stdin.write(json.dumps(frame) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            err = proc.stderr.read()
            raise RuntimeError(f"no response to {method}; stderr: {err[:400]}")
        return json.loads(line)

    caps = {}
    if negotiate:
        caps = {"extensions": {"io.modelcontextprotocol/ui": {
            "mimeTypes": ["text/html;profile=mcp-app"]}}}
    meta = {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": caps,
        "io.modelcontextprotocol/clientInfo": {"name": "proof", "version": "0"},
    }
    out = {}
    out["discover"] = call("server/discover", {"_meta": meta})
    out["tools"] = call("tools/list", {"_meta": meta})
    if APPS_URI is not None:
        out["resources"] = call("resources/list", {"_meta": meta})
        out["tree"] = call("resources/read", {"uri": APPS_URI, "_meta": meta})
    if PROBE_TOOL is not None:
        out["probe"] = call("tools/call", {"name": PROBE_TOOL, "arguments": {}, "_meta": meta})
    out["legacy"] = call("initialize", {
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {"name": "proof", "version": "0"},
    })
    proc.stdin.close()
    proc.wait(timeout=30)
    return out


def main():
    a = run_session(False)
    b = run_session(True)
    failures = []

    def check(label, cond, detail=""):
        print(("PASS " if cond else "FAIL ") + label + (f" — {detail}" if detail and not cond else ""))
        if not cond:
            failures.append(label)

    dres = a["discover"].get("result", {})
    instructions = dres.get("instructions", "")
    tools = a["tools"].get("result", {}).get("tools", [])
    names = [t["name"] for t in tools]
    first_line = instructions.split("\n")[0] if instructions else ""

    if SECTION in ("all", "protocol"):
        # Era guard: legacy initialize refused
        legacy_err = a["legacy"].get("error", {})
        check("legacy initialize refused with -32022",
              legacy_err.get("code") == -32022,
              f"got {json.dumps(a['legacy'])[:200]}")

        # Discover sanity
        check("discover returns result", bool(dres), json.dumps(a["discover"])[:200])
        check("discover carries instructions", len(instructions) > 0)

        # Tools identical across sessions (byte-identity of the tools array)
        ta = json.dumps(a["tools"].get("result", {}).get("tools", []), sort_keys=True)
        tb = json.dumps(b["tools"].get("result", {}).get("tools", []), sort_keys=True)
        check("tools/list identical with and without negotiation", ta == tb and len(ta) > 10)

        if PROBE_TOOL is not None:
            # Tool text results byte-identical (structural degradation)
            def text_of(resp):
                r = resp.get("result", {})
                return json.dumps(r.get("content", []), sort_keys=True)
            check(f"{PROBE_TOOL} text byte-identical across sessions",
                  text_of(a["probe"]) == text_of(b["probe"]) and len(text_of(a["probe"])) > 2,
                  f"A={text_of(a['probe'])[:120]} B={text_of(b['probe'])[:120]}")

        if APPS_URI is not None:
            # Apps surface in negotiated session
            bres = b["tree"].get("result", {})
            contents = bres.get("contents", [])
            check("resources/read of ui:// tree succeeds (negotiated)",
                  len(contents) == 1 and contents[0].get("mimeType") == "text/html;profile=mcp-app",
                  json.dumps(b["tree"])[:200])
            rlist = b["resources"].get("result", {}).get("resources", [])
            check("resources/list carries the tree resource",
                  any(r.get("uri") == APPS_URI for r in rlist))

            # Discover in negotiated session advertises the ui extension
            caps = b["discover"].get("result", {}).get("capabilities", {})
            exts = caps.get("extensions", {}) or {}
            check("discover advertises io.modelcontextprotocol/ui",
                  "io.modelcontextprotocol/ui" in exts,
                  f"extensions={list(exts.keys())}")

    if SECTION in ("all", "instructions"):
        # Instructions limits (from the served string, ground truth)
        check("instructions non-empty and <= 2048 chars", 0 < len(instructions) <= 2048,
              f"len={len(instructions)}")
        check("instructions first line <= 250 chars", len(first_line) <= 250,
              f"len={len(first_line)}")
        check("instructions first line names a tool",
              any(n in first_line for n in names), f"first_line={first_line[:80]}")
        import re
        called = re.findall(r"\bCall ([a-z_]+)\b", instructions)
        check("every 'Call <name>' in instructions is a real tool",
              all(c in names for c in called), f"called={called} tools={names}")

    print(f"tools: {names}")
    print(f"instructions: {len(instructions)} chars, first line {len(first_line)} chars")
    if failures:
        print(f"PROOF FAILED: {failures}")
        sys.exit(1)
    print("PROOF OK")


if __name__ == "__main__":
    main()
