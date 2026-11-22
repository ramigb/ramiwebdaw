"""Tiny MCP stdio client for rdaw-headless. Usage: from mcp import Daw; d=Daw(); d("tool", **args)"""
import json, subprocess
BIN = "target/debug/rdaw-headless"  # run from the repo root
class Daw:
    def __init__(self):
        self.p = subprocess.Popen([BIN, "--mcp-stdio"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
        self.n = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "beat", "version": "0"}})
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
    def rpc(self, method, params):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        while True:
            m = json.loads(self.p.stdout.readline())
            if m.get("id") == self.n: return m
    def __call__(self, tool, **args):
        r = self.rpc("tools/call", {"name": tool, "arguments": args})
        res = r.get("result") or {}
        text = "".join(c.get("text", "") for c in res.get("content", []))
        if "error" in r or res.get("isError"): raise RuntimeError(f"{tool}: {r.get('error') or text}")
        try: return json.loads(text)
        except ValueError: return text
