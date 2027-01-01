"""Trace each rejected reply to the facts that caused it, using the real binaries and no model calls.

Every fact of a rejected reply is sent back alone through `prospector decide` with a canned provider
reply. Controlled probes vary one property of a fact at a time. Completed turns whose saved
recommendation is empty although the model sent one are replayed with and without `claims`.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import re
import sys
from collections import Counter
from pathlib import Path
from typing import Any

import cases as suite
from run_eval import ARMS, DEFAULT_BIN, HERE, Sandbox, scrub

QUOTE = "4 to 9 days"
PROBE = {
    "range_unit_d": {"value": 4, "upper": 9, "unit": "d"},
    "range_unit_days": {"value": 4, "upper": 9, "unit": "days"},
    "upper_endpoint_alone_unit_d": {"value": 9, "unit": "d"},
    "upper_endpoint_alone_unit_days": {"value": 9, "unit": "days"},
    "lower_endpoint_alone_unit_d": {"value": 4, "unit": "d"},
    "lower_endpoint_alone_unit_days": {"value": 4, "unit": "days"},
    "upper_endpoint_cropped_quote": {"value": 9, "unit": "d", "quote": "9 days"},
    "single_number_unit_d": {"value": 11, "unit": "d", "quote": "11 days"},
    "single_number_unit_days": {"value": 11, "unit": "days", "quote": "11 days"},
}
SHARED_UNIT = {
    "list_item_unit_d": ("cyclic_dsm", {"value": 7, "unit": "d", "quote": "engineering days needed to remove it: auth -> ledger 7"}),
    "list_item_unit_1": ("cyclic_dsm", {"value": 7, "unit": "1", "quote": "auth -> ledger 7"}),
    "elided_rate_unit": ("rival_models", {"value": 5, "upper": 30, "unit": "1/s", "quote": "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30"}),
    "stated_rate_unit": ("rival_models", {"value": 200, "upper": 400, "unit": "1/s", "quote": "Ash predicts 200 to 400 waits per second"}),
}


def shown(binary: str, brief: str, patch: dict[str, Any]) -> bool:
    """Whether the printed answer contains the model's own recommendation."""
    with Sandbox(binary, "unused", [json.dumps({"patch": patch})]) as box:
        _, out, _ = box.call(["decide", "-", "--provider", "claude"], brief, 60)
    return patch["recommendation"] in out


def replay(binary: str, brief: str, patch: dict[str, Any]) -> str | None:
    """None when the reply is accepted, otherwise the error the owner would see."""
    with Sandbox(binary, "unused", [json.dumps({"patch": patch})]) as box:
        rc, _, err = box.call(["decide", "-", "--provider", "claude"], brief, 60)
    return None if rc == 0 else err.removeprefix("Provider proposal rejected after one repair. ")


def parse(reply: str | None) -> dict[str, Any]:
    found = re.search(r"\{.*\}", reply or "", re.S)
    try:
        return json.loads(found[0]) if found else {}
    except ValueError:
        return {}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--results", type=Path, default=HERE / "results_baseline_vs_v8.json")
    ap.add_argument("--out", type=Path, default=HERE / "results_rejection_diagnosis.json")
    args = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    bins = {a: str(DEFAULT_BIN / f"prospector-{a}.exe") for a in ARMS}
    briefs = {c["id"]: c["brief"] for c in suite.CASES}
    runs = json.loads(args.results.read_text(encoding="utf-8"))["runs"]

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        def send(arm: str, case: str, fact: dict[str, Any]) -> Any:
            return pool.submit(replay, bins[arm], briefs[case], {"objective": "Replay.", "facts": [fact]})

        probe = {}
        for name, change in PROBE.items():
            fact = {"id": "x", "text": "x", "kind": "supplied", "quote": QUOTE, "quality": "hard_bound", **change}
            probe[name] = {a: send(a, "stnu_schedule_days", fact) for a in ARMS}
        for name, (case, change) in SHARED_UNIT.items():
            fact = {"id": "x", "text": "x", "kind": "supplied", "quality": "estimate", **change}
            probe[name] = {a: send(a, case, fact) for a in ARMS}
        dropped = []
        for r in runs:
            patch = parse(r["exchanges"][-1]["reply"]).get("patch") or {}
            if r["completed"] and patch.get("recommendation") and not (r["decision"] or {}).get("recommendation"):
                bare = {k: v for k, v in patch.items() if k != "claims"}
                dropped.append((r, patch, {f"{a}_{n}": pool.submit(shown, bins[a], briefs[r["case"]], q) for a in ARMS for n, q in (("as_sent", patch), ("without_claims", bare))}))
        rejected = []
        for r in runs:
            for i, e in enumerate(r["exchanges"]):
                follow = r["exchanges"][i + 1]["repair_reason"] if i + 1 < len(r["exchanges"]) else None
                reason = follow or (r["error"] if i + 1 == len(r["exchanges"]) and "rejected after" in (r["error"] or "") else None)
                if reason:
                    facts = (parse(e["reply"]).get("patch") or {}).get("facts") or []
                    rejected.append((r, i, reason, [(f, send(r["arm"], r["case"], f)) for f in facts]))
        rows = []
        for r, i, reason, facts in rejected:
            bad = [{**{k: f.get(k) for k in ("id", "kind", "quote", "value", "upper", "unit", "quality")}, "error": fut.result()} for f, fut in facts if fut.result()]
            rows.append({"case": r["case"], "arm": r["arm"], "trial": r["trial"], "reply": i + 1, "turn_completed": r["completed"],
                         "reason": reason, "facts_sent": len(facts), "facts_rejected_alone": bad})
        out = {"probe_quote": QUOTE, "probe": {n: {a: f.result() or "accepted" for a, f in v.items()} for n, v in probe.items()},
               "rejections_by_reason": Counter(r["reason"].removeprefix("Provider proposal rejected after one repair. ") for r in rows), "rejected_replies": rows,
               "erased_recommendations": [{"case": r["case"], "arm": r["arm"], "trial": r["trial"], "model_recommendation": p["recommendation"], "claims": p.get("claims"),
                                           "recommendation_shown_on_replay": {n: f.result() for n, f in v.items()}} for r, p, v in dropped]}
    args.out.write_text(scrub(json.dumps(out, indent=2, ensure_ascii=False)) + "\n", encoding="utf-8")
    for n, v in out["probe"].items():
        print(f"{n:34}", {a: m[:40] for a, m in v.items()})
    for r in out["erased_recommendations"]:
        print("erased:", r["case"], r["arm"], r["trial"], r["recommendation_shown_on_replay"])
    for r in rows:
        print(r["case"], r["arm"], f"t{r['trial']} reply {r['reply']} completed={r['turn_completed']}", r["reason"][:110])
        for f in r["facts_rejected_alone"]:
            print("    ", {k: f[k] for k in ("quote", "value", "upper", "unit")})


if __name__ == "__main__":
    main()
