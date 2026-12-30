"""Measure cold MCP calls with synthetic inputs, separate stores and no providers."""

import argparse
import hashlib
import json
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

EXAMPLES = Path(__file__).resolve().parents[3] / "examples" / "decisions"


def invoke(binary, root, body):
    request = dict(jsonrpc="2.0", id=1, method="tools/call",
                   params=dict(name="prospect_decision", arguments=body))
    env = dict(os.environ, PROSPECTOR_WORKSPACES=str(root), PATH=str(root / "no-provider"))
    payload = (json.dumps(request) + "\n").encode()
    start = time.perf_counter_ns()
    result = subprocess.run([binary, "mcp"], input=payload, capture_output=True, timeout=30,
                            check=True, env=env, cwd=root.parent)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    packet = json.loads(result.stdout)["result"]
    text = packet["content"][0]["text"]
    if packet["isError"] or json.loads(text) != packet["structuredContent"]:
        raise ValueError("MCP error or inconsistent text and structured replies")
    return packet["structuredContent"], dict(elapsed_ms=elapsed, text_bytes=len(text.encode()),
                                             rpc_bytes=len(result.stdout), request_bytes=len(payload))


def signature(body, rich):
    decision = body["decision"]
    checks = decision.get("results", [])
    sig = dict(revision=body["revision"], focus=body["focus"], status=decision["status"],
               checks=[(c["id"], c["status"]) for c in checks])
    if rich:
        sig.update(answer=body["answer"], warning=body.get("verification_note"),
                   action=decision.get("selection", {}).get("action"),
                   commitment=decision.get("commitment"), stale=decision.get("stale"),
                   sources=[(f["id"], f["revision"]) for f in body["facts"]],
                   details=[(c["summary"], c.get("limitations", []),
                             c.get("assumptions", []) or [
                                 decision["assumptions"][i] for i in c.get("assumption_ids", [])
                             ]) for c in checks])
    return sig


def sample(binary, root, case, compact):
    data = json.loads((EXAMPLES / (case + ".json")).read_text("utf8"))
    identity = {"response_format": "turn"} if compact else {}
    for action in ("decide", "get", "commit", "undo"):
        request = dict(action=action, **identity)
        if action == "decide":
            request.update(data)
        if action in ("commit", "undo"):
            request.update(revision=1 if action == "commit" else 2, operation_id=case + action)
        if action == "commit":
            request["patch"] = {"commitment": "Preserve the original evidence."}
        view, metrics = invoke(binary, root, request)
        if compact and view.get("response_format") != "turn":
            raise ValueError("compact request ignored")
        if view["workspace_id"] != identity.setdefault("workspace_id", view["workspace_id"]):
            raise ValueError("workspace changed")
        yield action, view, metrics


def measure(v3, v4, repeats):
    if repeats < 1:
        raise ValueError("use positive repeats")
    variants = [("v3", v3), ("v4", v4), ("turn", v4)]
    stats = {name: [] for name, _ in variants}
    with tempfile.TemporaryDirectory() as directory:
        for i in range(repeats):
            for case in ("city", "audio", "study"):
                views = {}
                for name, binary in variants:
                    root = Path(directory) / f"{name}-{case}-{i}"
                    views[name] = {}
                    for action, view, metrics in sample(binary, root, case, name == "turn"):
                        views[name][action] = view
                        stats[name].append(dict(case=case, action=action, **metrics))
                for action, view in views["turn"].items():
                    for baseline in ("v3", "v4"):
                        rich = baseline == "v4"
                        if signature(view, rich) != signature(views[baseline][action], rich):
                            raise ValueError(f"{case}/{action} changed relative to {baseline}")
            variants.append(variants.pop(0))
    summary = {}
    for name, calls in stats.items():
        summary[name] = dict(calls=len(calls), text_bytes=sum(c["text_bytes"] for c in calls),
                             rpc_bytes=sum(c["rpc_bytes"] for c in calls),
                             median_cold_ms=statistics.median(c["elapsed_ms"] for c in calls))
    ratio = summary["turn"]["text_bytes"] / summary["v3"]["text_bytes"]
    return dict(summary=summary, reduction=1 - ratio, meets_target=ratio <= .4, samples=stats,
                sha256={name: hashlib.sha256(binary.read_bytes()).hexdigest()
                        for name, binary in (("v3", v3), ("v4", v4))})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("v3", type=Path)
    parser.add_argument("v4", type=Path)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    report = measure(args.v3.resolve(), args.v4.resolve(), args.repeats)
    print(json.dumps(report, indent=2))
    if args.check and not report["meets_target"]:
        raise SystemExit("reduction below 60%")
