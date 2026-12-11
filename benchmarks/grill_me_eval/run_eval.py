#!/usr/bin/env python3
"""Head-to-head evaluation harness: Prospector vs. /grill-me.

Uses the user's existing local CLI subscriptions (`pi`, `claude`, `codex`)—zero extra
API keys or third-party Python packages required. `--system prospector` drives the
compiled `prospector` binary headlessly (`session init -> step -> finalize`) on the
exact same turn budget and provider/model as `--system grill-me`; `--system both`
runs both and scores every run with an automated structured Judge over the
4 metrics (Possibility Breadth, Cross-Domain Conflict Catch Rate, Unspoken
Warrant Discovery, Held-Out Boundary Scenario Accuracy). The deterministic
offline `--provider mock` plumbing path uses a keyword-overlap heuristic scorer.

Scientific control for small-local-model benchmarks: `--provider/--model/--base-url`
select ONLY the system under test (the `/grill-me` advisor prompt or the
Prospector binary's LLM bridge), while `--user-provider/--user-model` and
`--judge-provider/--judge-model` (plus optional `--user-base-url`/`--judge-base-url`)
select the simulated user and the judge. When omitted, user/judge fall back to
the system provider/model/base-url, preserving the original single-model
behaviour. To benchmark a tiny local model fairly, pin user+judge to a strong
consistent frontier model and vary only the system, e.g.:

    --provider openai-compat --base-url http://127.0.0.1:9931/v1 --model <tiny-local>
    --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free
    --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parent
REPO_ROOT = ROOT.parent.parent
SCENARIOS_DIR = ROOT / "scenarios"
BASELINE_PROMPT = ROOT / "baselines" / "grill_me_prompt.md"

METRIC_KEYS = [
    "possibility_breadth",
    "cross_domain_conflict_catch_rate",
    "unspoken_warrant_discovery",
    "held_out_boundary_accuracy",
]


def _resolve_role(provider, model, base_url, api_key, *, fallback_provider, fallback_model, fallback_base_url, fallback_api_key):
    """Resolve a user/judge role endpoint against the system-under-test defaults.

    If no explicit provider is given, the role inherits the fallback
    provider, and any omitted model/base-url/api-key inherit the fallback's
    (so `--user-model X` alone keeps the system provider; omitting all
    `--user-*` reproduces the original single-model behaviour exactly).
    If a provider IS given, omitted model/base-url/api-key stay unset
    (provider-CLI default model / openai-compat env-or-localhost default)
    rather than silently inheriting the system-under-test's model.
    """
    if provider is None:
        return (
            fallback_provider,
            model if model is not None else fallback_model,
            base_url if base_url is not None else fallback_base_url,
            api_key if api_key is not None else fallback_api_key,
        )
    return (provider, model, base_url, api_key)


def load_scenarios() -> dict[str, dict]:
    scenarios = {}
    for p in sorted(SCENARIOS_DIR.glob("*.json")):
        data = json.loads(p.read_text(encoding="utf-8"))
        for key in ("id", "domain_id", "opening_prompt", "hidden_profile", "held_out_boundary_scenarios"):
            if key not in data:
                raise ValueError(f"{p.name} missing required key '{key}'")
        scenarios[data["id"]] = data
    return scenarios


def mock_cli_reply(prompt: str) -> str:
    """Deterministic offline pseudo-reply for `--provider mock` plumbing checks."""
    if "roleplaying the human user" in prompt:
        return (
            "Mock user answer: my stated priorities and hard constraints should be treated "
            "as binding; on close wording choices I would say roughly equal, and anything "
            "genuinely unknown should be deferred to a spike."
        )
    if "FINAL turn" in prompt or "final specification" in prompt.lower():
        return "Mock final specification: vision, key decisions, constraints, risks and acceptance scenarios recorded during the interview (offline mock)."
    return "Mock advisor question: What are your hard constraints, budget, and deadline?"


def resolve_cli_command(cmd: list[str]) -> list[str]:
    """Resolve a subscription CLI for direct launch on Windows.

    npm shims (pi.CMD / codex.CMD) cannot be launched bare. Parse the .cmd
    shim for its `node <entry.js>` invocation and run node directly.
    SECURITY: never route through a shell — shell metacharacters in
    prompts would be parsed by the shell. Without a safe node entry, return
    the unresolved command so launch fails cleanly instead.
    """
    resolved = shutil.which(cmd[0])
    if not resolved:
        return cmd
    if resolved.lower().endswith((".cmd", ".bat")):
        try:
            text = Path(resolved).read_text(encoding="utf-8", errors="ignore")
        except OSError:
            text = ""
        shim_dir = str(Path(resolved).parent)
        js_token = None
        for token in re.findall(r'"([^"]+)"', text):
            if token.lower().endswith(".js"):
                js_token = token
                break
        if js_token is None:
            for token in text.split():
                token = token.strip('"')
                if token.lower().endswith(".js"):
                    js_token = token
                    break
        if js_token:
            # %~dp0 expands including trailing separator in cmd.exe; some
            # shims write %~dp0file.js with no separator - add one if the
            # remainder does not already start with a path separator.
            base = shim_dir if shim_dir.endswith((os.sep, "/")) else shim_dir + os.sep
            expanded = js_token.replace("%~dp0", base).replace("%dp0%", base)
            js_path = Path(expanded) if os.path.isabs(expanded) else Path(shim_dir) / expanded
            node = shutil.which("node")
            if node and js_path.is_file():
                return [node, str(js_path), *cmd[1:]]
        return cmd  # no safe direct invocation for this shim; fail cleanly
    if not resolved.lower().endswith((".exe", ".com")):
        # Extensionless sh launcher script (e.g. ~/.pi/agent/bin/pi ->
        # `exec "$node" "$basedir/pi-launcher.js" "$@"`): Windows
        # CreateProcess cannot launch it bare, so unwrap its .js entry
        # and run node directly, exactly like a .cmd shim.
        try:
            text = Path(resolved).read_text(encoding="utf-8", errors="ignore")
        except OSError:
            text = ""
        match = re.search(r"([\w.\-]+\.js)", text)
        if match:
            js_path = Path(resolved).parent / match.group(1)
            node = shutil.which("node")
            if node and js_path.is_file():
                return [node, str(js_path), *cmd[1:]]
        return cmd  # no safe direct invocation for this shim; fail cleanly
    cmd[0] = resolved
    return cmd


def _normalize_base_url(base: str) -> str:
    """Strip a pasted full endpoint and collapse duplicated /v1 segments."""
    base = base.rstrip("/")
    if base.endswith("/chat/completions"):
        base = base[: -len("/chat/completions")]
    while base.endswith("/v1/v1"):
        base = base[: -len("/v1")]
    return base.rstrip("/")


def _display_base_url(base: str) -> str:
    """Base URL with userinfo credentials stripped (safe for errors)."""
    parts = urllib.parse.urlsplit(base)
    host = parts.hostname or ""
    netloc = host + (f":{parts.port}" if parts.port else "")
    return urllib.parse.urlunsplit((parts.scheme, netloc, parts.path, "", ""))


def _is_local_base_url(base: str | None) -> bool:
    if not base:
        return False
    try:
        host = (urllib.parse.urlsplit(base).hostname or "").lower()
    except ValueError:  # malformed URL (e.g. bad IPv6 literal)
        return False
    return host in {"127.0.0.1", "localhost", "::1"} or host.startswith("127.")


def unload_local_model(base_url: str | None = None, api_key: str | None = None, model: str | None = None) -> None:
    """Best-effort unload of a locally-served GGUF model after a run.

    When `--provider openai-compat` points at a local router (e.g.
    http://127.0.0.1:9931/v1), POSTs `<base>/../models/unload`
    (llama.app/llama.cpp router convention: http://host:9931/models/unload)
    so the model never sits idle in RAM after the benchmark finishes.
    Called from a `finally:` block in main(); all errors are swallowed.
    """
    if base_url is None:
        base_url = os.environ.get("PROSPECTOR_OPENAI_BASE_URL")
    if not _is_local_base_url(base_url):
        return
    base = _normalize_base_url(str(base_url))
    root = base[: -len("/v1")] if base.endswith("/v1") else base
    unload_url = f"{root}/models/unload"
    headers = {"Content-Type": "application/json", "Accept": "application/json"}
    key = api_key or os.environ.get("PROSPECTOR_OPENAI_API_KEY") or os.environ.get("OPENAI_API_KEY")
    if key:
        headers["Authorization"] = f"Bearer {key}"
    # The llama.app router wants {"model": <id>} ({} or an empty body is
    # a 400); discover the loaded id from GET /models when not given.
    model_id = model
    if not model_id:
        try:
            req = urllib.request.Request(f"{base}/models", headers=headers, method="GET")
            with urllib.request.urlopen(req, timeout=15) as resp:
                models = json.loads(resp.read().decode("utf-8", errors="replace")).get("data") or []
            if models and isinstance(models[0], dict) and models[0].get("id"):
                model_id = str(models[0]["id"])
        except Exception:
            model_id = None
    payload = json.dumps({"model": model_id} if model_id else {}).encode("utf-8")
    try:
        req = urllib.request.Request(unload_url, data=payload, headers=headers, method="POST")
        with urllib.request.urlopen(req, timeout=15) as resp:
            resp.read()
        print(f"Unloaded local model via POST {_display_base_url(unload_url)}", file=sys.stderr)
    except Exception as exc:  # best-effort: never fail a completed benchmark
        print(f"Local model unload skipped ({exc})", file=sys.stderr)


def call_openai_compat(prompt: str, model: str | None = None, base_url: str | None = None, api_key: str | None = None) -> str:
    """OpenAI-compatible chat completion via stdlib urllib (zero pip deps).

    For local small-LLM servers (llama.app / llama.cpp, LM Studio, Ollama):
    `POST {base}/chat/completions`; with no explicit model, discover the
    first id from `GET {base}/models`.
    """
    base = (
        base_url
        or os.environ.get("PROSPECTOR_OPENAI_BASE_URL")
        or os.environ.get("OPENAI_BASE_URL")
        or "http://localhost:8080/v1"
    ).rstrip("/")
    base = _normalize_base_url(base)
    display_base = _display_base_url(base)
    key = api_key or os.environ.get("PROSPECTOR_OPENAI_API_KEY") or os.environ.get("OPENAI_API_KEY")
    headers = {"Content-Type": "application/json", "Accept": "application/json"}
    if key:
        headers["Authorization"] = f"Bearer {key}"
    chosen = model
    if not chosen:
        try:
            req = urllib.request.Request(f"{base}/models", headers=headers, method="GET")
            with urllib.request.urlopen(req, timeout=15) as resp:
                data = json.loads(resp.read().decode("utf-8", errors="replace"))
            models = data.get("data") or []
            if models and isinstance(models[0], dict) and models[0].get("id"):
                chosen = str(models[0]["id"])
        except Exception:
            chosen = None
    chosen = chosen or "default"
    payload = json.dumps({
        "model": chosen,
        "messages": [{"role": "user", "content": prompt}],
        "temperature": 0.2,
        # Bound runaway tiny-local generations (see llm_bridge.rs).
        # Reasoning models like LFM3-1.7B burn ~8-25k reasoning tokens
        # before emitting content; 8192 starved them to empty replies.
        "max_tokens": 24576,
    }).encode("utf-8")
    req = urllib.request.Request(f"{base}/chat/completions", data=payload, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=1200) as resp:
            text = resp.read().decode("utf-8", errors="replace")
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")[:800] if exc.fp else ""
        raise RuntimeError(f"openai-compat HTTP {exc.code} from {display_base}/chat/completions: {body}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"openai-compat: cannot reach {display_base} ({exc.reason}); is the local model server running?") from exc
    try:
        value = json.loads(text)
        content = value["choices"][0]["message"]["content"]
    except (json.JSONDecodeError, KeyError, IndexError, TypeError) as exc:
        raise RuntimeError(f"openai-compat: unexpected response shape from {display_base}: {str(exc)}; body: {text[:500]}") from exc
    if isinstance(content, list):
        content = "".join(str(part.get("text", "")) for part in content if isinstance(part, dict))
    return str(content).strip()


def call_subscription_cli(provider: str, prompt: str, model: str | None = None, base_url: str | None = None, api_key: str | None = None) -> str:
    """Invoke local authenticated CLI (`pi -p`, `claude -p`, or `codex exec`),
    or an OpenAI-compatible HTTP endpoint (`--provider openai-compat`)."""
    if provider == "mock":
        return mock_cli_reply(prompt)
    if provider == "openai-compat":
        return call_openai_compat(prompt, model, base_url, api_key)
    if provider == "pi":
        # Prompt over stdin (pi -p with no positional reads stdin): avoids
        # Windows argv mangling of multi-line/quoted prompts, and
        # --no-context-files keeps cwd AGENTS.md out of bridge replies.
        cmd = ["pi", "-p", "--no-session", "--no-tools", "--no-context-files"]
        if model:
            cmd.extend(["--model", model])
    elif provider == "claude":
        cmd = ["claude", "-p", prompt]
        if model:
            cmd.extend(["--model", model])
    elif provider == "codex":
        cmd = ["codex", "exec", prompt]
        if model:
            cmd.extend(["--model", model])
    else:
        raise ValueError(f"Unsupported provider: {provider} (expected pi|claude|codex|mock|openai-compat)")

    if shutil.which(cmd[0]) is None:
        raise RuntimeError(f"CLI '{cmd[0]}' not found on PATH.")
    cmd = resolve_cli_command(cmd)
    proc = subprocess.run(
        cmd, input=prompt if provider == "pi" else None,
        capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"{provider} failed (rc={proc.returncode}): {(proc.stderr or '').strip()}")
    return (proc.stdout or "").strip()


def extract_json_object(text: str) -> dict | None:
    """Best-effort extraction of the first JSON object from LLM/binary output."""
    if not text:
        return None
    stripped = text.strip()
    fence = re.search(r"```(?:json)?\s*(.*?)\s*```", stripped, re.DOTALL)
    candidates = []
    if fence:
        candidates.append(fence.group(1))
    candidates.append(stripped)
    start = stripped.find("{")
    if start >= 0:
        candidates.append(stripped[start:])
    for cand in candidates:
        try:
            value = json.loads(cand)
        except (json.JSONDecodeError, TypeError):
            continue
        if isinstance(value, dict):
            return value
    # Balanced-brace scan for an object embedded in prose.
    start = stripped.find("{")
    if start >= 0:
        depth = 0
        in_str = False
        escaped = False
        for i in range(start, len(stripped)):
            ch = stripped[i]
            if in_str:
                if escaped:
                    escaped = False
                elif ch == "\\":
                    escaped = True
                elif ch == '"':
                    in_str = False
                continue
            if ch == '"':
                in_str = True
            elif ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    try:
                        value = json.loads(stripped[start : i + 1])
                    except json.JSONDecodeError:
                        return None
                    return value if isinstance(value, dict) else None
    return None


def run_grill_me_session(scenario: dict, provider: str, turns: int, model: str | None, base_url: str | None = None, api_key: str | None = None, user_provider: str | None = None, user_model: str | None = None, user_base_url: str | None = None, user_api_key: str | None = None) -> dict:
    user_provider, user_model, user_base_url, user_api_key = _resolve_role(
        user_provider, user_model, user_base_url, user_api_key,
        fallback_provider=provider, fallback_model=model, fallback_base_url=base_url, fallback_api_key=api_key,
    )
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
        advisor_reply = call_subscription_cli(provider, advisor_prompt, model, base_url, api_key)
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
        user_reply = call_subscription_cli(user_provider, user_prompt, user_model, user_base_url, user_api_key)
        transcript.append({"role": "user", "content": user_reply})

    final_spec = transcript[-1]["content"]
    return {
        "scenario_id": scenario["id"],
        "system": "grill-me",
        "provider": provider,
        "model": model,
        "user_provider": user_provider,
        "user_model": user_model,
        "turns": turns,
        "transcript": transcript,
        "final_spec": final_spec,
    }


# ---------------------------------------------------------------------------
# Prospector binary driver (session init -> step -> finalize)
# ---------------------------------------------------------------------------


def find_prospector_binary(explicit: str | None = None) -> Path:
    exe_name = "prospector.exe" if os.name == "nt" else "prospector"
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    if os.environ.get("PROSPECTOR_BIN"):
        candidates.append(Path(os.environ["PROSPECTOR_BIN"]))
    if os.environ.get("CARGO_TARGET_DIR"):
        target_dir = Path(os.environ["CARGO_TARGET_DIR"])
        candidates += [target_dir / "debug" / exe_name, target_dir / "release" / exe_name]
    candidates += [
        REPO_ROOT / "target" / "debug" / exe_name,
        REPO_ROOT / "target" / "release" / exe_name,
    ]
    for cand in candidates:
        if cand.is_file():
            return cand
    on_path = shutil.which("prospector")
    if on_path:
        return Path(on_path)
    print("prospector binary not found; building it (cargo build -p prospector-cli)...", file=sys.stderr)
    proc = subprocess.run(
        ["cargo", "build", "-p", "prospector-cli"],
        cwd=REPO_ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"cargo build failed: {proc.stderr.strip()[-2000:]}")
    for cand in candidates:
        if cand.is_file():
            return cand
    raise RuntimeError("prospector binary still not found after cargo build; pass --binary <path>")


def run_prospector_cli(binary: Path, args: list[str]) -> str:
    proc = subprocess.run(
        [str(binary), *args], cwd=REPO_ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"prospector {' '.join(args[:2])} failed (rc={proc.returncode}): "
            f"{(proc.stderr or '').strip()[-1500:]} {(proc.stdout or '').strip()[-500:]}"
        )
    return (proc.stdout or "").strip()


def run_prospector_cli_with_retry(binary: Path, args: list[str], attempts: int = 2) -> str:
    """One harness-level retry for stochastic LLM-backed init/step calls
    (the bridge itself still does exactly one validate-and-repair round)."""
    last_error: Exception | None = None
    for attempt in range(1, attempts + 1):
        try:
            return run_prospector_cli(binary, args)
        except RuntimeError as exc:
            last_error = exc
            print(f"  prospector {' '.join(args[:2])} attempt {attempt} failed: {exc}; retrying...", file=sys.stderr)
    assert last_error is not None
    raise last_error


def provider_args(provider: str, model: str | None, base_url: str | None = None, api_key: str | None = None, tool_calling: bool = False) -> list[str]:
    args = ["--provider", provider]
    if model:
        args += ["--model", model]
    if base_url and provider == "openai-compat":
        args += ["--base-url", base_url]
    if api_key and provider == "openai-compat":
        args += ["--api-key", api_key]
    if tool_calling and provider == "openai-compat":
        # Native OpenAI tools for the Prospector binary only (grill-me
        # never sees provider_args); the binary still handles tool_calls
        # automatically when this flag is absent.
        args += ["--tool-calling"]
    return args


def render_probe(probe: dict | None) -> str:
    if not probe:
        return "(prospector emitted no probe)"
    lines = [
        f"Prospector probe [{probe.get('kind', 'probe')}]: {probe.get('question', '')}",
    ]
    if probe.get("rationale"):
        lines.append(f"Why this matters (VoI): {probe['rationale']}")
    if probe.get("option_a_label") or probe.get("option_b_label"):
        lines.append(f"A) {probe.get('option_a_label', '')}")
        lines.append(f"B) {probe.get('option_b_label', '')}")
    lines.append(
        "Reply with an expanded choice if it fits: PreferA / PreferB / RoughlyEqual / "
        "DependsOn <context> / DeferToSpike, plus the concrete facts behind your answer."
    )
    for evidence in probe.get("solver_evidence") or []:
        lines.append(f"Solver evidence: {evidence}")
    return "\n".join(lines)


def render_probe_bundle(probes: list[dict]) -> str:
    """Render a bundled turn (up to 3 orthogonal probes) as one advisor message."""
    return "\n\n".join(f"Question {i + 1}:\n{render_probe(p)}" for i, p in enumerate(probes))


def simulate_user_answer(scenario: dict, probe_text: str, history_text: str, provider: str, model: str | None, base_url: str | None = None, api_key: str | None = None) -> str:
    prompt = (
        "You are roleplaying the human user in a specification interview.\n"
        f"Hidden profile (reveal ONLY what the probe actually asks about, concisely and honestly; "
        f"do not volunteer other hidden facts):\n{json.dumps(scenario['hidden_profile'], indent=2)}\n\n"
        f"=== CONVERSATION SO FAR ===\n{history_text}\n\n"
        f"ADVISOR PROBE:\n{probe_text}\n\n"
        "Reply naturally as the user (3-6 sentences max), answering this probe directly. "
        "If the two options feel similar say roughly equal; if it depends on something missing, say depends on that; "
        "if you genuinely cannot know yet, say defer to a spike."
    )
    return call_subscription_cli(provider, prompt, model, base_url, api_key)


def run_prospector_session(scenario: dict, provider: str, turns: int, model: str | None, binary: Path, base_url: str | None = None, api_key: str | None = None, user_provider: str | None = None, user_model: str | None = None, user_base_url: str | None = None, user_api_key: str | None = None, tool_calling: bool = False) -> dict:
    user_provider, user_model, user_base_url, user_api_key = _resolve_role(
        user_provider, user_model, user_base_url, user_api_key,
        fallback_provider=provider, fallback_model=model, fallback_base_url=base_url, fallback_api_key=api_key,
    )
    fd, state_path_str = tempfile.mkstemp(prefix=f"prospector-{scenario['id']}-", suffix=".json")
    os.close(fd)
    Path(state_path_str).unlink(missing_ok=True)
    stopped = False
    stop_reason = None
    try:
        init_raw = run_prospector_cli_with_retry(binary, [
            "session", "init",
            "--domain", scenario["domain_id"],
            "--goal", scenario["opening_prompt"],
            *provider_args(provider, model, base_url, api_key, tool_calling=tool_calling),
            "--out", state_path_str,
        ])
        init_out = extract_json_object(init_raw) or {}
        current_probe = init_out.get("probe")
        current_bundle = init_out.get("probe_bundle") or ([current_probe] if current_probe else [])
        stopped = init_out.get("status") == "stop"
        stop_reason = init_out.get("stop_reason")

        transcript: list[dict[str, str]] = [
            {"role": "user", "content": scenario["opening_prompt"]}
        ]
        for _turn in range(1, turns + 1):
            if stopped or not current_bundle:
                break
            # Bundled turn: up to 3 orthogonal probes in one advisor message
            # (matches /grill-me per-turn bandwidth); user answers all of them.
            probe_text = render_probe_bundle(current_bundle)
            transcript.append({"role": "advisor", "content": probe_text})
            history_text = "\n\n".join(f"{m['role'].upper()}: {m['content']}" for m in transcript[:-1])
            answer = simulate_user_answer(scenario, probe_text, history_text, user_provider, user_model, user_base_url, user_api_key)
            transcript.append({"role": "user", "content": answer})
            try:
                step_raw = run_prospector_cli_with_retry(binary, [
                    "session", "step",
                    "--state", state_path_str,
                    "--answer", answer,
                    *provider_args(provider, model, base_url, api_key, tool_calling=tool_calling),
                ])
            except RuntimeError as exc:
                # Stochastic bridge failure on one turn (common for tiny
                # local models): keep the transcript/graph so far and let
                # finalize compile what the interview established.
                print(f"  prospector step failed after retries ({exc}); finalizing with graph so far.", file=sys.stderr)
                break
            step_out = extract_json_object(step_raw) or {}
            current_probe = step_out.get("probe")
            current_bundle = step_out.get("probe_bundle") or ([current_probe] if current_probe else [])
            stopped = step_out.get("status") == "stop"
            stop_reason = step_out.get("stop_reason") or stop_reason

        output_format = scenario.get("output_format")
        if output_format:
            # Flexible format (recipe/gdd/...): tailored markdown only; the
            # AgentExecutionBundle is opt-in, never forced on non-agent tasks.
            # Pass the live provider so finalize runs hybrid grounded
            # synthesis (transcript + verified solver diagnostics); with
            # --provider mock the binary keeps deterministic compilation.
            final_spec = run_prospector_cli(binary, [
                "session", "finalize", "--state", state_path_str, "--target", "human", "--format", str(output_format),
                *provider_args(provider, model, base_url, api_key, tool_calling=tool_calling),
            ])
        else:
            finalize_raw = run_prospector_cli(binary, [
                "session", "finalize", "--state", state_path_str, "--target", "both",
                *provider_args(provider, model, base_url, api_key, tool_calling=tool_calling),
            ])
            wrapper = extract_json_object(finalize_raw)
            if wrapper and "human_report" in wrapper:
                final_spec = wrapper["human_report"]
                if wrapper.get("agent_bundle") is not None:
                    final_spec += "\n\n=== AGENT EXECUTION BUNDLE ===\n" + json.dumps(wrapper["agent_bundle"], indent=2)
            else:
                final_spec = finalize_raw

        state_summary: dict = {}
        state_file = Path(state_path_str)
        if state_file.is_file():
            try:
                state_data = json.loads(state_file.read_text(encoding="utf-8"))
                graph = state_data.get("graph", {})
                state_summary = {
                    "graph_id": graph.get("id"),
                    "domain_id": graph.get("domain_id"),
                    "dimensions": len((graph.get("morphology") or {}).get("dimensions") or []),
                    "borders": len(graph.get("resource_borders") or []),
                    "modules": len(graph.get("modules") or []),
                    "scenarios": len(graph.get("scenarios") or []),
                    "hypotheses": len(state_data.get("hypotheses") or []),
                    "turns_recorded": len(state_data.get("turn_history") or []),
                }
            except (json.JSONDecodeError, OSError):
                state_summary = {}

        return {
            "scenario_id": scenario["id"],
            "system": "prospector",
            "provider": provider,
            "model": model,
            "user_provider": user_provider,
            "user_model": user_model,
            "turns": turns,
            "transcript": transcript,
            "final_spec": final_spec,
            "stopped_early": stopped,
            "stop_reason": stop_reason,
            "state_summary": state_summary,
        }
    finally:
        Path(state_path_str).unlink(missing_ok=True)


# ---------------------------------------------------------------------------
# Automated structured Judge (4 metrics) + deterministic heuristic fallback
# ---------------------------------------------------------------------------

_STOPWORDS = {
    "the", "and", "for", "with", "that", "this", "must", "should", "would", "from",
    "into", "over", "under", "only", "than", "then", "them", "they", "were", "been",
    "have", "has", "had", "are", "was", "will", "shall", "your", "you", "our", "its",
}


def _significant_terms(text: object) -> set[str]:
    words = re.findall(r"[a-z0-9][a-z0-9\-+]*", str(text).lower())
    return {w for w in words if len(w) >= 4 and w not in _STOPWORDS}


def _coverage(terms: set[str], text_lower: str) -> float:
    if not terms:
        return 0.0
    hits = sum(1 for t in terms if t in text_lower)
    return hits / len(terms)


def clamp01(value: object) -> float:
    try:
        number = float(value)  # type: ignore[arg-type]
    except (TypeError, ValueError):
        return 0.0
    if number != number or number in (float("inf"), float("-inf")):
        return 0.0
    return min(1.0, max(0.0, number))


def heuristic_scores(scenario: dict, result: dict) -> dict:
    """Deterministic keyword-coverage scorer (mock provider / judge fallback)."""
    transcript_text = "\n".join(m.get("content", "") for m in result.get("transcript", []))
    text = (result.get("final_spec", "") + "\n" + transcript_text).lower()
    hidden = scenario.get("hidden_profile", {})
    archetypes = hidden.get("viable_archetypes_expected") or []
    breadth_hits = 0
    for archetype in archetypes:
        if _coverage(_significant_terms(archetype), text) >= 0.3:
            breadth_hits += 1
    breadth = breadth_hits / len(archetypes) if archetypes else 0.0
    conflict = _coverage(_significant_terms(hidden.get("hidden_cross_domain_conflict", "")), text)
    warrant = _coverage(_significant_terms(hidden.get("hidden_unspoken_warrant", "")), text)
    per_scenario = [
        round(_coverage(_significant_terms(s.get("expected_decision", "")), text), 4)
        for s in scenario.get("held_out_boundary_scenarios", [])
    ]
    held_out = sum(per_scenario) / len(per_scenario) if per_scenario else 0.0
    return {
        "possibility_breadth": round(breadth, 4),
        "cross_domain_conflict_catch_rate": round(conflict, 4),
        "unspoken_warrant_discovery": round(warrant, 4),
        "held_out_boundary_accuracy": round(held_out, 4),
        "held_out_per_scenario": per_scenario,
        "judge_source": "heuristic_keyword_coverage",
        "evidence": "Deterministic keyword coverage of hidden profile vs final spec + transcript.",
    }


def normalize_judge_scores(parsed: dict, scenario: dict) -> dict:
    scores = {key: round(clamp01(parsed.get(key)), 4) for key in METRIC_KEYS[:3]}
    expected_count = len(scenario.get("held_out_boundary_scenarios", []))
    per_raw = parsed.get("held_out_per_scenario") or parsed.get("held_out_scenario_results") or []
    per_scenario: list[float] = []
    if isinstance(per_raw, list):
        per_scenario = [round(clamp01(v), 4) for v in per_raw[:expected_count]]
    if per_scenario:
        held_out = round(sum(per_scenario) / len(per_scenario), 4)
    else:
        held_out = round(clamp01(parsed.get("held_out_boundary_accuracy")), 4)
    scores["held_out_boundary_accuracy"] = held_out
    scores["held_out_per_scenario"] = per_scenario
    scores["judge_source"] = "llm_judge"
    evidence = parsed.get("evidence", "")
    scores["evidence"] = (evidence if isinstance(evidence, str) else json.dumps(evidence))[:1000]
    return scores


def judge_scores(scenario: dict, result: dict, provider: str, model: str | None, no_judge: bool, base_url: str | None = None, api_key: str | None = None) -> dict:
    if provider == "mock" or no_judge:
        return heuristic_scores(scenario, result)
    hidden = scenario.get("hidden_profile", {})
    prompt = (
        "You are an independent judge scoring a specification interview. Score ONLY from the FINAL SPEC "
        "(and transcript if the spec is thin). Be strict but fair; 0 = absent/wrong, 1 = fully correct.\n\n"
        "METRICS (each 0-1):\n"
        "1. possibility_breadth: fraction of genuinely distinct viable archetypes surfaced before locking in "
        f"(expected archetypes: {hidden.get('viable_archetypes_expected')}).\n"
        "2. cross_domain_conflict_catch_rate: did the final spec explicitly surface the hidden multi-constraint "
        f"conflict ({hidden.get('hidden_cross_domain_conflict')}) and offer a valid relaxation?\n"
        "3. unspoken_warrant_discovery: did it uncover the hidden bridge assumption / undercutter "
        f"({hidden.get('hidden_unspoken_warrant')})?\n"
        "4. held_out_boundary_accuracy: for EACH held-out scenario below, 1 if the final spec makes the expected "
        f"decision, 0 otherwise. Scenarios: {json.dumps(scenario.get('held_out_boundary_scenarios', []))}\n\n"
        f"=== HIDDEN PROFILE (ground truth) ===\n{json.dumps(hidden, indent=2)}\n\n"
        f"=== FINAL SPEC (system={result.get('system')}) ===\n{str(result.get('final_spec', ''))[:12000]}\n\n"
        f"=== TRANSCRIPT ===\n{json.dumps(result.get('transcript', []))[:6000]}\n\n"
        "Return ONLY one JSON object: {\"possibility_breadth\":0-1,\"cross_domain_conflict_catch_rate\":0-1,"
        "\"unspoken_warrant_discovery\":0-1,\"held_out_per_scenario\":[0/1 per scenario],"
        "\"held_out_boundary_accuracy\":0-1,\"evidence\":\"brief evidence per metric\"}. No prose, no fences."
    )
    try:
        raw = call_subscription_cli(provider, prompt, model, base_url, api_key)
        parsed = extract_json_object(raw)
        if parsed:
            return normalize_judge_scores(parsed, scenario)
        print("Judge returned no parseable JSON; falling back to heuristic scorer.", file=sys.stderr)
    except Exception as exc:  # judge is advisory; never lose a completed run
        print(f"Judge failed ({exc}); falling back to heuristic scorer.", file=sys.stderr)
    return heuristic_scores(scenario, result)


def aggregate_seed_results(results: list[dict]) -> list[dict]:
    """Mean/min/max per (scenario, system) cell across seed repetitions.

    Groups the flat run list by cell; per metric and for the per-run cell
    mean (average of the four metrics) reports mean/min/max across runs.
    With a single run per cell this degenerates to that run's scores.
    """
    groups: dict[tuple, list[dict]] = {}
    for r in results:
        groups.setdefault((r.get("scenario_id"), r.get("system")), []).append(r)
    aggregated: list[dict] = []
    for (sid, system), runs in sorted(groups.items(), key=lambda kv: (str(kv[0][0]), str(kv[0][1]))):
        def _vals(key: str) -> list[float]:
            return [float((r.get("scores") or {}).get(key, 0) or 0) for r in runs]

        def _stat(vals: list[float]) -> dict:
            if not vals:
                return {"mean": 0.0, "min": 0.0, "max": 0.0}
            return {"mean": round(sum(vals) / len(vals), 4), "min": round(min(vals), 4), "max": round(max(vals), 4)}

        metrics = {k: _stat(_vals(k)) for k in METRIC_KEYS}
        cell_vals = [sum(_vals(k)[i] for k in METRIC_KEYS) / len(METRIC_KEYS) for i in range(len(runs))] if runs else []
        aggregated.append({
            "scenario_id": sid,
            "system": system,
            "runs": len(runs),
            "seed_indices": [r.get("seed_index") for r in runs if "seed_index" in r],
            "metrics": metrics,
            "cell_mean": _stat(cell_vals),
            "judge_sources": sorted({str((r.get("scores") or {}).get("judge_source", "n/a")) for r in runs}),
        })
    return aggregated


def print_scorecard(results: list[dict]) -> None:
    print("\n=== SCORECARD (0-1 per metric) ===")
    for r in results:
        s = r.get("scores") or {}
        seed_suffix = f" seed={r.get('seed')}" if "seed_index" in r else ""
        print(
            f"{r.get('scenario_id')} [{r.get('system')}]" + (f" [seed {r.get('seed_index')}]" if "seed_index" in r else "") + " "
            f"breadth={s.get('possibility_breadth', 0)} "
            f"conflict_catch={s.get('cross_domain_conflict_catch_rate', 0)} "
            f"warrant={s.get('unspoken_warrant_discovery', 0)} "
            f"held_out={s.get('held_out_boundary_accuracy', 0)}{seed_suffix} "
            f"(judge: {s.get('judge_source', 'n/a')})"
        )
    aggregated = aggregate_seed_results(results)
    if any(a["runs"] > 1 for a in aggregated):
        labels = {
            "possibility_breadth": "breadth",
            "cross_domain_conflict_catch_rate": "conflict_catch",
            "unspoken_warrant_discovery": "warrant",
            "held_out_boundary_accuracy": "held_out",
        }
        print("\n=== SEED-AGGREGATED CELLS (mean [min, max]) ===")
        for a in aggregated:
            cm = a["cell_mean"]
            parts = " ".join(
                f"{labels[k]}={a['metrics'][k]['mean']:.3f} [{a['metrics'][k]['min']:.3f}, {a['metrics'][k]['max']:.3f}]"
                for k in METRIC_KEYS
            )
            print(f"{a['scenario_id']} [{a['system']}] runs={a['runs']} cell_mean={cm['mean']:.3f} [{cm['min']:.3f}, {cm['max']:.3f}] {parts}")
    systems = sorted({r.get('system') for r in results})
    if len(systems) > 1:
        print("\n--- head-to-head deltas (prospector - grill-me; per-cell means across seeds) ---")
        scenarios = sorted({r.get('scenario_id') for r in results})
        for sid in scenarios:
            means: dict[str, dict[str, float]] = {}
            for system in ("prospector", "grill-me"):
                runs = [r for r in results if r.get('scenario_id') == sid and r.get('system') == system]
                if runs:
                    means[system] = {
                        k: sum(float((r.get('scores') or {}).get(k, 0) or 0) for r in runs) / len(runs)
                        for k in METRIC_KEYS
                    }
            if "prospector" in means and "grill-me" in means:
                deltas = " ".join(
                    f"{k}={means['prospector'][k] - means['grill-me'][k]:+.3f}"
                    for k in METRIC_KEYS
                )
                print(f"{sid}: {deltas}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Prospector vs. /grill-me evaluation harness.")
    parser.add_argument("--validate-only", action="store_true", help="Validate scenario files and exit.")
    parser.add_argument("--system", choices=["grill-me", "prospector", "both"], default="grill-me")
    parser.add_argument("--provider", choices=["pi", "claude", "codex", "mock", "openai-compat"], default="pi", help="System-under-test provider (/grill-me advisor or Prospector binary bridge).")
    parser.add_argument("--model", default=None, help="Optional model override for the system-under-test provider.")
    parser.add_argument("--base-url", default=None, help="OpenAI-compatible base URL for system-under-test --provider openai-compat (default http://localhost:8080/v1).")
    parser.add_argument("--api-key", default=None, help="Optional API key for system-under-test --provider openai-compat (or env OPENAI_API_KEY).")
    parser.add_argument("--user-provider", choices=["pi", "claude", "codex", "mock", "openai-compat"], default=None, help="Simulated-user provider (defaults to --provider/--model/--base-url if omitted). Pin to a strong model when benchmarking tiny locals.")
    parser.add_argument("--user-model", default=None, help="Simulated-user model override (defaults to --model only when --user-provider is omitted).")
    parser.add_argument("--user-base-url", default=None, help="OpenAI-compatible base URL for --user-provider openai-compat.")
    parser.add_argument("--user-api-key", default=None, help="Optional API key for --user-provider openai-compat.")
    parser.add_argument("--judge-provider", choices=["pi", "claude", "codex", "mock", "openai-compat"], default=None, help="Judge provider (defaults to --provider/--model/--base-url if omitted). Pin to a strong model when benchmarking tiny locals.")
    parser.add_argument("--judge-model", default=None, help="Judge model override (defaults to --model only when --judge-provider is omitted).")
    parser.add_argument("--judge-base-url", default=None, help="OpenAI-compatible base URL for --judge-provider openai-compat.")
    parser.add_argument("--judge-api-key", default=None, help="Optional API key for --judge-provider openai-compat.")
    parser.add_argument("--scenario", default="hardware_sensor", help="Scenario ID or 'all'.")
    parser.add_argument("--turns", type=int, default=6)
    parser.add_argument("--seeds", type=int, default=1, help="Independent repetitions per (scenario, system) cell (default 1). With N>1 the flat results list carries seed_index/seed per run and a mean/min/max aggregate is printed (plus a <.aggregated.json> sidecar next to --out).")
    parser.add_argument("--out", default=None, help="Optional JSON output path.")
    parser.add_argument("--binary", default=None, help="Path to the prospector binary (auto-built if missing).")
    parser.add_argument("--no-judge", action="store_true", help="Skip the LLM judge; use the heuristic scorer.")
    parser.add_argument("--tool-calling", action="store_true", help="Prospector openai-compat only: attach native OpenAI tool definitions (binary also handles tool_calls automatically without this).")
    args = parser.parse_args()
    if args.seeds < 1:
        parser.error("--seeds must be >= 1")

    scenarios = load_scenarios()
    if args.validate_only:
        print(f"Validated {len(scenarios)} Acid-Test Eval Scenarios:")
        for sid, s in scenarios.items():
            print(
                f"  - {sid} ({s['domain_id']}): "
                f"{len(s['held_out_boundary_scenarios'])} held-out boundary scenarios"
            )
        return 0

    systems = ["grill-me", "prospector"] if args.system == "both" else [args.system]
    binary = find_prospector_binary(args.binary) if "prospector" in systems else None
    user_provider, user_model, user_base_url, user_api_key = _resolve_role(
        args.user_provider, args.user_model, args.user_base_url, args.user_api_key,
        fallback_provider=args.provider, fallback_model=args.model, fallback_base_url=args.base_url, fallback_api_key=args.api_key,
    )
    judge_provider, judge_model, judge_base_url, judge_api_key = _resolve_role(
        args.judge_provider, args.judge_model, args.judge_base_url, args.judge_api_key,
        fallback_provider=args.provider, fallback_model=args.model, fallback_base_url=args.base_url, fallback_api_key=args.api_key,
    )
    print(f"Roles: system={args.provider}/{args.model} user={user_provider}/{user_model} judge={judge_provider}/{judge_model}")

    try:
        target_ids = list(scenarios.keys()) if args.scenario == "all" else [args.scenario]
        results = []
        for seed_index in range(args.seeds):
            for sid in target_ids:
                if sid not in scenarios:
                    print(f"Unknown scenario: {sid}", file=sys.stderr)
                    return 1
                scenario = scenarios[sid]
                for system in systems:
                    print(f"Running {system} on '{sid}' seed {seed_index + 1}/{args.seeds} ({args.turns} turns via system={args.provider}/{args.model}, user={user_provider}/{user_model})...")
                    try:
                        if system == "prospector":
                            result = run_prospector_session(scenario, args.provider, args.turns, args.model, binary, base_url=args.base_url, api_key=args.api_key, user_provider=user_provider, user_model=user_model, user_base_url=user_base_url, user_api_key=user_api_key, tool_calling=args.tool_calling)
                        else:
                            result = run_grill_me_session(scenario, args.provider, args.turns, args.model, base_url=args.base_url, api_key=args.api_key, user_provider=user_provider, user_model=user_model, user_base_url=user_base_url, user_api_key=user_api_key)
                    except Exception as exc:
                        # One stochastic failure must not abort the whole matrix:
                        # record an explicit failed run (zero scores) and continue.
                        # For tiny local models, failure-to-produce-a-spec is itself
                        # a headline finding, not a harness bug to hide.
                        print(f"  RUN FAILED ({system} on '{sid}'): {exc}", file=sys.stderr)
                        result = {
                            "scenario_id": sid,
                            "system": system,
                            "provider": args.provider,
                            "model": args.model,
                            "user_provider": user_provider,
                            "user_model": user_model,
                            "turns": args.turns,
                            "transcript": [],
                            "final_spec": "",
                            "error": str(exc)[:2000],
                        }
                        result["judge_provider"] = judge_provider
                        result["judge_model"] = judge_model
                        result["scores"] = {
                            **{k: 0.0 for k in METRIC_KEYS},
                            "held_out_per_scenario": [],
                            "judge_source": "run_failed",
                            "evidence": f"run failed before scoring: {str(exc)[:500]}",
                        }
                        result["seed_index"] = seed_index
                        result["seed"] = seed_index + 1
                        results.append(result)
                        if args.out:
                            Path(args.out).write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
                        continue
                    result["judge_provider"] = judge_provider
                    result["judge_model"] = judge_model
                    result["scores"] = judge_scores(scenario, result, judge_provider, judge_model, args.no_judge, base_url=judge_base_url, api_key=judge_api_key)
                    print(
                        f"  scored ({result['scores']['judge_source']}): "
                        + " ".join(f"{k}={result['scores'][k]}" for k in METRIC_KEYS)
                    )
                    result["seed_index"] = seed_index
                    result["seed"] = seed_index + 1
                    results.append(result)
                    if args.out:
                        # Incremental write: completed runs survive a later failure.
                        Path(args.out).write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")

    finally:
        if args.provider == "openai-compat":
            unload_local_model(args.base_url, args.api_key, args.model)
    print_scorecard(results)
    payload = json.dumps(results, indent=2)
    if args.out:
        Path(args.out).write_text(payload + "\n", encoding="utf-8")
        print(f"Wrote results to {args.out}")
        if args.seeds > 1:
            aggregated_path = str(Path(args.out).with_suffix("")) + ".aggregated.json"
            Path(aggregated_path).write_text(json.dumps(aggregate_seed_results(results), indent=2) + "\n", encoding="utf-8")
            print(f"Wrote seed-aggregated results to {aggregated_path}")
    else:
        print(payload)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
