"""Minimal stdio JSON-RPC client for `prospector mcp`, shared by both parts."""

from __future__ import annotations

import json
import os
import subprocess
import time
from typing import Any


class Mcp:
    def __init__(self, binary: str, workspaces: str) -> None:
        self.proc = subprocess.Popen(
            [binary, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=os.environ | {"PROSPECTOR_WORKSPACES": workspaces},
        )
        self.next_id = 0
        self.last_ms = 0.0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "eval", "version": "0"}})

    def rpc(self, method: str, params: dict[str, Any]) -> dict[str, Any]:
        self.next_id += 1
        line = (json.dumps({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}) + "\n").encode()
        t0 = time.perf_counter()
        self.proc.stdin.write(line)
        self.proc.stdin.flush()
        raw = self.proc.stdout.readline()
        self.last_ms = (time.perf_counter() - t0) * 1000  # to the full reply line, before parsing it
        reply = json.loads(raw)
        if "error" in reply:
            raise RuntimeError(reply["error"])
        return reply["result"]

    def call(self, tool: str, args: dict[str, Any]) -> dict[str, Any]:
        res = self.rpc("tools/call", {"name": tool, "arguments": args})
        if res.get("isError"):
            raise RuntimeError(json.dumps(res.get("structuredContent"))[:400])
        return res["structuredContent"]

    def close(self) -> None:
        self.proc.stdin.close()
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()

    def __enter__(self) -> "Mcp":
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()
