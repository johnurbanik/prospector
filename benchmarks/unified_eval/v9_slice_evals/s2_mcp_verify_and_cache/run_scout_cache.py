"""Part B: `prospect_scout` latency on the real 168-paper corpus, baseline vs cached index.

Each repeat starts one fresh server per arm on its own copy of `research/texts/`, then sends the same
requests to both in alternation, so background load hits both arms alike. Only the copies are edited.
Times are wall clock from writing the request to reading the whole reply line.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import platform
import shutil
import tempfile
import time
from ctypes import wintypes
from pathlib import Path
from statistics import median
from typing import Any

from mcp_client import Mcp

HERE = Path(__file__).resolve().parent
CORPUS = HERE.parents[3] / "research" / "texts"
ARMS = ("baseline", "integrated")
QUERIES = (
    "dynamic controllability simple temporal network with uncertainty",
    "minimal unsatisfiable subset conflict explanation QuickXplain",
    "expected information gain question selection",
    "grounded extension abstract argumentation acceptability",
    "design structure matrix tearing feedback cycles",
    "preference elicitation pairwise comparison inconsistency",
    "outranking relation veto threshold ELECTRE",
    "premature commitment design fixation",
    "morphological analysis cross-consistency assessment",
    "large language model clarifying questions ambiguity",
)
TOKEN = "zyxquorvaxtl"


class _Counters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
        (n, ctypes.c_size_t) for n in (
            "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
            "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage", "PrivateUsage")]


def memory_mb(m: Mcp) -> dict[str, float] | None:
    if os.name != "nt":
        return None
    c = _Counters()
    c.cb = ctypes.sizeof(c)
    fn = ctypes.WinDLL("psapi").GetProcessMemoryInfo
    fn.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]
    if not fn(int(m.proc._handle), ctypes.byref(c), c.cb):
        return None
    return {k: round(v / 2**20, 1) for k, v in (("rss", c.WorkingSetSize), ("private", c.PrivateUsage), ("peak_rss", c.PeakWorkingSetSize))}


def comparable(out: dict[str, Any]) -> str:
    return json.dumps({k: v for k, v in out.items() if k != "cache_hit"}, sort_keys=True)


def one_repeat(binaries: dict[str, str], n: int) -> dict[str, Any]:
    rows: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory(prefix="v9-scout-", ignore_cleanup_errors=True) as tmp:
        dirs = {a: Path(tmp) / a / "texts" for a in ARMS}
        for a in ARMS:
            shutil.copytree(CORPUS, dirs[a])
            # Read once so neither arm pays for a cold disk. "Cold" below means a cold index.
            for p in dirs[a].iterdir():
                p.read_bytes()
        servers = {a: Mcp(binaries[a], str(Path(tmp) / f"ws-{a}")) for a in ARMS}
        try:
            idle = {a: memory_mb(servers[a]) for a in ARMS}

            def ask(label: str, query: str, i: int) -> None:
                outs = {}
                for a in ARMS if (i + n) % 2 == 0 else ARMS[::-1]:
                    outs[a] = servers[a].call("prospect_scout", {"query": query, "dir": str(dirs[a]), "top_k": 8})
                    rows.append({
                        "repeat": n, "step": label, "arm": a, "query": query, "ms": round(servers[a].last_ms, 2),
                        "cache_hit": outs[a].get("cache_hit"), "documents_indexed": outs[a]["documents_indexed"],
                        "top_hit": outs[a]["hits"][0]["citation"] if outs[a]["hits"] else None,
                        "finds_new_token": any(TOKEN in h["excerpt"] for h in outs[a]["hits"]),
                    })
                rows[-1]["same_reply_as_other_arm"] = rows[-2]["same_reply_as_other_arm"] = len({comparable(o) for o in outs.values()}) == 1

            ask("q1_cold", QUERIES[0], 0)
            for i, q in enumerate(QUERIES[1:], 1):
                ask(f"q{i + 1}_warm", q, i)
            warm = {a: memory_mb(servers[a]) for a in ARMS}
            ask("token_before_edit", TOKEN, 10)
            for a in ARMS:
                with sorted(dirs[a].glob("*.txt"))[0].open("a", encoding="utf-8") as f:
                    f.write(f"\n{TOKEN} retention threshold is 42 percent.\n")
            ask("post_edit", TOKEN, 11)
            ask("post_edit_warm", QUERIES[1], 12)
            return {"rows": rows, "memory_mb": {a: {"idle": idle[a], "after_10_queries": warm[a]} for a in ARMS}}
        finally:
            for s in servers.values():
                s.close()


def cpu_busy(seconds: float = 1.0) -> float | None:
    """Percent of all CPU time in use, to show how noisy the machine was."""
    if os.name != "nt":
        return None
    def read() -> tuple[int, int]:
        t = [wintypes.FILETIME() for _ in range(3)]
        ctypes.windll.kernel32.GetSystemTimes(*map(ctypes.byref, t))
        idle, kern, user = ((x.dwHighDateTime << 32) + x.dwLowDateTime for x in t)
        return idle, kern + user
    a = read()
    time.sleep(seconds)
    b = read()
    return round(100 * (1 - (b[0] - a[0]) / (b[1] - a[1])), 1)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--baseline", required=True)
    ap.add_argument("--integrated", required=True)
    ap.add_argument("--repeats", type=int, default=5)
    ap.add_argument("--out", type=Path, default=HERE / "results_scout_cache.json")
    args = ap.parse_args()
    binaries = {a: str(Path(getattr(args, a)).resolve(strict=True)) for a in ARMS}
    files = [p for p in CORPUS.iterdir() if p.is_file()]
    busy = [cpu_busy()]
    reps = []
    for n in range(args.repeats):
        reps.append(one_repeat(binaries, n))
        busy.append(cpu_busy())
        print("repeat", n, "done", flush=True)
    rows = [r for rep in reps for r in rep["rows"]]

    def ms(arm: str, want: Any) -> list[float]:
        return [r["ms"] for r in rows if r["arm"] == arm and want(r["step"])]

    def stats(xs: list[float]) -> dict[str, float]:
        return {"median": round(median(xs), 2), "min": min(xs), "max": max(xs), "n": len(xs)}

    steps = {
        "q1_cold": lambda s: s == "q1_cold", "q2_to_q10": lambda s: s.startswith("q") and s.endswith("_warm"),
        "post_edit": lambda s: s == "post_edit", "post_edit_warm": lambda s: s == "post_edit_warm",
        "all_baseline_style_queries": lambda s: s.startswith("q"),
    }
    lat = {a: {k: stats(ms(a, f)) for k, f in steps.items()} for a in ARMS}
    session = {a: [round(sum(r["ms"] for r in rep["rows"] if r["arm"] == a and r["step"].startswith("q")), 1) for rep in reps] for a in ARMS}
    expect_hit = lambda s: s not in ("q1_cold", "post_edit")  # noqa: E731
    mem = lambda a, when, k: round(median(rep["memory_mb"][a][when][k] for rep in reps), 1)  # noqa: E731
    summary = {
        "suite": "v9_slice_evals/s2_mcp_verify_and_cache", "part": "B", "repeats": args.repeats,
        "corpus": {"files": len(files), "bytes": sum(p.stat().st_size for p in files)},
        "machine": {"platform": platform.platform(), "logical_cpus": os.cpu_count(), "cpu_busy_percent_samples": busy},
        "latency_ms": lat,
        "speedup": {
            "warm_integrated_vs_baseline_all_queries": round(lat["baseline"]["all_baseline_style_queries"]["median"] / lat["integrated"]["q2_to_q10"]["median"], 2),
            "warm_integrated_vs_baseline_same_queries": round(lat["baseline"]["q2_to_q10"]["median"] / lat["integrated"]["q2_to_q10"]["median"], 2),
            "ten_query_session": round(median(session["baseline"]) / median(session["integrated"]), 2),
            "cold_q1": round(lat["baseline"]["q1_cold"]["median"] / lat["integrated"]["q1_cold"]["median"], 2),
        },
        "ten_query_session_ms": session,
        "cache_flags_as_expected": all(r["cache_hit"] is expect_hit(r["step"]) for r in rows if r["arm"] == "integrated"),
        "post_edit_finds_new_token": {a: all(r["finds_new_token"] for r in rows if r["arm"] == a and r["step"] == "post_edit") for a in ARMS},
        "token_absent_before_edit": not any(r["finds_new_token"] for r in rows if r["step"] == "token_before_edit"),
        "replies_identical_between_arms": all(r["same_reply_as_other_arm"] for r in rows),
        "memory_mb_median": {a: {f"{w}_{k}": mem(a, w, k) for w in ("idle", "after_10_queries") for k in ("rss", "private", "peak_rss")} for a in ARMS}
        if os.name == "nt" else None,
    }
    args.out.write_text(json.dumps({"summary": summary, "memory": [r["memory_mb"] for r in reps], "rows": rows}, indent=1) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=1))


if __name__ == "__main__":
    main()
