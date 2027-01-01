"""Second pass over the retained Part A dialogues. It makes no new agent runs and changes no judge score.

1. Recomputes `advice_names_winner`. The first version wanted the economy advice to name the loop's
   actions (Salvage, Forage), but the advice there is a price for Sell or Inn.
2. Counts how `verify` was used: after a standalone solve, or instead of one.
3. Positive control: plants one wrong number in each final baseline record and asks the same model
   auditor to find it, so that "0 wrong statements" can be interpreted.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import copy
import json
import re
from pathlib import Path

import cases as v9_cases
import run_verify_ablation as part_a

SOLVERS = {part_a.MCP_PREFIX + n for n in ("prospect_options", "prospect_schedule", "prospect_check", "prospect_models")}
# The number that is corrupted in each case's turn 2 record, and its replacement.
PLANT = {
    "bom_verify_and_record": ("292", "297"), "dsm_verify_and_record": ("280", "284"),
    "stnu_verify_and_record": ("29", "27"), "dynamics_verify_and_record": ("7.2", "6.8"),
}


def plant(saved: list, old: str, new: str) -> tuple[list, str] | None:
    """Change one occurrence in the recommendation or rationale, as a copying slip would."""
    out = copy.deepcopy(saved)
    for w in out:
        for d in w["decisions"]:
            for field in ("recommendation", "rationale"):
                text, n = re.subn(rf"(?<![\d.]){re.escape(old)}(?![\d]|\.\d)", new, d[field], count=1)
                if n:
                    d[field] = text
                    at = text.index(new)
                    return out, text[max(0, at - 60):at + 40]
    return None


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--results", type=Path, default=part_a.HERE / "results_verify_ablation.json")
    args = ap.parse_args()
    data = json.loads(args.results.read_text(encoding="utf-8"))
    by_id = {c["id"]: c for c in v9_cases.all_cases()}
    usage = {a: {"turns": 0, "standalone_solver_calls": 0, "verify_operations": 0, "turns_solving_before_verify": 0,
                 "turns_verify_without_prior_solve": 0, "turn_1_mcp_calls": 0, "turn_2_mcp_calls": 0,
                 "live_solver_records_after_turn_2": 0, "of_which_match_turn_2_oracle": 0} for a in part_a.ARMS}
    named = {a: [0, 0] for a in part_a.ARMS}
    jobs = []
    for c in data["cases"]:
        case = by_id[c["id"]]
        c["expect"] = case["expect"]
        for t in c["trials"]:
            for arm, run in t["arms"].items():
                u = usage[arm]
                for i, turn in enumerate(run["turns"]):
                    fixed = part_a.audit(case, i, turn["saved"], None)["advice_names_winner"]
                    run["audit"][i]["advice_names_winner"] = fixed
                    named[arm][i] += fixed
                    mcp = [x for x in turn["tool_calls"] if x["name"].startswith(part_a.MCP_PREFIX)]
                    ver = [n for n, x in enumerate(mcp) if "verify" in part_a.actions(x)]
                    solve = [n for n, x in enumerate(mcp) if x["name"] in SOLVERS]
                    u["turns"] += 1
                    u[f"turn_{i + 1}_mcp_calls"] += len(mcp)
                    u["standalone_solver_calls"] += len(solve)
                    u["verify_operations"] += sum(part_a.actions(mcp[n]).count("verify") for n in ver if not mcp[n]["error"])
                    if ver:
                        u["turns_solving_before_verify" if solve and solve[0] < ver[0] else "turns_verify_without_prior_solve"] += 1
                final = run["turns"][-1]["saved"]
                recs = part_a.verify_records(final, case["solver"])
                u["live_solver_records_after_turn_2"] += len(recs)
                u["of_which_match_turn_2_oracle"] += sum(part_a.finding_matches(case["solver"], r, case["finding"][1]) for r in recs)
                if arm == "baseline":
                    planted = plant(final, *PLANT[c["id"]])
                    jobs.append((c["id"], t["trial"], case, run["turns"], planted))
        for row in data["summary"]["per_case"]:
            if row["id"] == c["id"]:
                for arm in part_a.ARMS:
                    row[arm]["advice_names_winner_t1_t2"] = [
                        sum(t["arms"][arm]["audit"][i]["advice_names_winner"] for t in c["trials"]) for i in (0, 1)]

    def check(job: tuple) -> dict:
        cid, trial, case, turns, planted = job
        if planted is None:
            return {"case": cid, "trial": trial, "planted": None, "caught": None}
        record, context = planted
        found = part_a.audit_by_model(case, [*turns[:-1], turns[-1] | {"saved": record}], data["summary"]["model"])
        new = PLANT[cid][1]
        return {"case": cid, "trial": trial, "planted": context, "caught": any(new in w["quote"] for w in found["wrong"]), "audit": found}

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        control = list(pool.map(check, jobs))
    for arm in part_a.ARMS:
        data["summary"]["arms"][arm]["advice_names_winner_t1_t2"] = named[arm]
    data["summary"]["post_hoc"] = {
        "tool_use": usage,
        "auditor_positive_control": {"planted": sum(c["planted"] is not None for c in control), "caught": sum(bool(c["caught"]) for c in control), "runs": control},
    }
    args.results.write_text(part_a.v8.scrub(json.dumps(data, indent=1, ensure_ascii=False)) + "\n", encoding="utf-8")
    print(json.dumps({"named": named} | data["summary"]["post_hoc"], indent=1, ensure_ascii=False))


if __name__ == "__main__":
    main()
