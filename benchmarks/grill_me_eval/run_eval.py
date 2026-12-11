#!/usr/bin/env python3
"""Head-to-head evaluation harness: Prospector vs. /grill-me.

Uses the user's existing local CLI subscriptions (`pi`, `claude`, `codex`)—zero extra
API keys or third-party Python packages required.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
SCENARIOS_DIR = ROOT / "scenarios"
BASELINE_PROMPT = ROOT / "baselines" / "grill_me_prompt.md"


def load_scenarios() -> dict[str, dict]:
    scenarios = {}
    for p in sorted(SCENARIOS_DIR.glob("*.json")):
        data = json.loads(p.read_text(encoding="utf-8"))
        for key in ("id", "domain_id", "opening_prompt", "hidden_profile", "held_out_boundary_scenarios"):
            if key not in data:
                raise ValueError(f"{p.name} missing required key '{key}'")
        scenarios[data["id"]] = data
    return scenarios


def call_subscription_cli(provider: str, prompt: str, model: str | None = None) -> str:
    """Invoke local authenticated CLI (`pi -p`, `claude -p`, or `codex exec`)."""
    if provider == "pi":
        cmd = ["pi", "-p", "--no-session", "--no-tools"]
        if model:
            cmd.extend(["--model", model])
        cmd.append(prompt)
    elif provider == "claude":
        cmd = ["claude", "-p", prompt]
        if model:
            cmd.extend(["--model", model])
    elif provider == "codex":
        cmd = ["codex", "exec", prompt]
    else:
        raise ValueError(f"Unsupported provider: {provider}")

    if shutil.which(cmd[0]) is None:
        raise RuntimeError(f"CLI '{cmd[0]}' not found on PATH.")

    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"{provider} failed (rc={proc.returncode}): {proc.stderr.strip()}")
    return proc.stdout.strip()


def run_grill_me_session(scenario: dict, provider: str, turns: int, model: str | None) -> dict:
    advisor_sys = BASELINE_PROMPT.read_text(encoding="utf-8").strip()
    transcript: list[dict[str, str]] = [
        {"role": "user", "content": scenario["opening_prompt"]}
    ]

    for turn in range(1, turns + 1):
        is_final = turn == turns
        history_text = "\n\n".join(
            f"{m['role'].upper()}: {m['content']}" for m in transcript
        )
        advisor_prompt = (
            f"{advisor_sys}\n\n"
            f"=== CONVERSATION SO FAR (Turn {turn}/{turns}) ===\n{history_text}\n\n"
            + (
                "This is the FINAL turn. Produce the complete structured specification now."
                if is_final
                else "Ask your next focused questions (1-3 max)."
            )
        )
        advisor_reply = call_subscription_cli(provider, advisor_prompt, model)
        transcript.append({"role": "advisor", "content": advisor_reply})
        if is_final:
            break

        user_prompt = (
            "You are roleplaying the human user in a specification interview.\n"
            f"Hidden profile (reveal ONLY what is asked, concisely and honestly):\n"
            f"{json.dumps(scenario['hidden_profile'], indent=2)}\n\n"
            f"=== CONVERSATION SO FAR ===\n{history_text}\n\n"
            f"ADVISOR: {advisor_reply}\n\n"
            "Reply naturally as the user (3-6 sentences max)."
        )
        user_reply = call_subscription_cli(provider, user_prompt, model)
        transcript.append({"role": "user", "content": user_reply})

    final_spec = transcript[-1]["content"]
    return {
        "scenario_id": scenario["id"],
        "system": "grill-me",
        "provider": provider,
        "turns": turns,
        "transcript": transcript,
        "final_spec": final_spec,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Prospector vs. /grill-me evaluation harness.")
    parser.add_argument("--validate-only", action="store_true", help="Validate scenario files and exit.")
    parser.add_argument("--system", choices=["grill-me", "prospector"], default="grill-me")
    parser.add_argument("--provider", choices=["pi", "claude", "codex"], default="pi")
    parser.add_argument("--model", default=None, help="Optional model override for the CLI provider.")
    parser.add_argument("--scenario", default="hardware_sensor", help="Scenario ID or 'all'.")
    parser.add_argument("--turns", type=int, default=6)
    parser.add_argument("--out", default=None, help="Optional JSON output path.")
    args = parser.parse_args()

    scenarios = load_scenarios()
    if args.validate_only:
        print(f"Validated {len(scenarios)} Acid-Test Eval Scenarios:")
        for sid, s in scenarios.items():
            print(
                f"  - {sid} ({s['domain_id']}): "
                f"{len(s['held_out_boundary_scenarios'])} held-out boundary scenarios"
            )
        return 0

    if args.system == "prospector":
        print(
            "Prospector live elicitation runner connects in Phase 2.1 (Subscription CLI Bridge). "
            "Use --system grill-me now to establish baseline scores.",
            file=sys.stderr,
        )
        return 2

    target_ids = list(scenarios.keys()) if args.scenario == "all" else [args.scenario]
    results = []
    for sid in target_ids:
        if sid not in scenarios:
            print(f"Unknown scenario: {sid}", file=sys.stderr)
            return 1
        print(f"Running {args.system} on '{sid}' ({args.turns} turns via {args.provider})...")
        results.append(run_grill_me_session(scenarios[sid], args.provider, args.turns, args.model))

    payload = json.dumps(results, indent=2)
    if args.out:
        Path(args.out).write_text(payload + "\n", encoding="utf-8")
        print(f"Wrote results to {args.out}")
    else:
        print(payload)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
