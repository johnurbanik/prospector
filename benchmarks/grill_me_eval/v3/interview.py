"""Run a public seven-turn regression against one built client and one provider.
This is a visible workflow diagnostic. It does not score decision quality.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
from time import monotonic

HERE = Path(__file__).resolve().parent
STAGES = ("opening", "reply-1", "reply-2", "reply-3", "memo", "correction", "preview")


def messages(case):
    def case_data(name):
        return json.loads((HERE / f"{name}.json").read_text(encoding="utf-8"))[case]

    owner = case_data("owner")
    turns = (case_data("openings"), *owner["replies"], owner["correction"], owner["preview"])
    return zip(STAGES, turns, strict=True)


def location(state):
    if "inline" in state:
        return {"inline": state["inline"]}
    return {"workspace_id": state["workspace_id"]}


def save(folder, name, data):
    with (folder / f"{name}.json").open("x", encoding="utf-8") as f:
        json.dump(data, f, indent=2, ensure_ascii=False)
        f.write("\n")


def interview(args):
    folder = args.output.resolve()
    binary = args.binary.resolve(strict=True)
    folder.mkdir(parents=True)
    work = folder / "work"
    work.mkdir()
    env = dict(os.environ, PROSPECTOR_WORKSPACES=str(folder / "private"))

    def call(action, **request):
        p = subprocess.run(
            [binary, "decision", action, "--json", "-"],
            input=json.dumps({"version": 1, **request}),
            text=True, encoding="utf-8", capture_output=True, cwd=work, env=env, timeout=160,
        )
        try:
            result = json.loads(p.stdout)
        except ValueError as e:
            raise RuntimeError(f"{action} returned no decision response, exit {p.returncode}") from e
        if p.returncode and "error" not in result:
            raise RuntimeError(f"{action} exited {p.returncode}")
        return result

    state = {}
    summary = []
    stop = None
    for stage, text in messages(args.case):
        body = dict(text=text, operation_id=stage, provider=args.provider)
        if args.model:
            body["model"] = args.model
        if state:
            body.update(location(state), revision=state["revision"])
        start = monotonic()
        result = call("decide", **body)
        elapsed = round(monotonic() - start, 2)
        save(folder, stage, result)
        if "error" in result:
            stop = result["error"]
        elif "clarification" in result:
            stop = "Clarification requested. No additional owner information was supplied."
        elif stage == "preview":
            if "preview" not in result:
                stop = "Hypothetical was not isolated."
            elif "inline" in state and result.get("inline") != state["inline"]:
                stop = "The temporary decision changed during preview."
            live = call("get", **location(state))
            for key in ("revision", "focus", "decision", "facts", "changes", "experiments"):
                if live.get(key) != state[key]:
                    stop = f"Preview changed the live {key}."
                    break
        elif "preview" in result:
            stop = "An earlier turn requires adoption. No proposal was accepted automatically."
        else:
            state = result
        row = dict(
            stage=stage, seconds=elapsed, revision=result.get("revision"),
            preview="preview" in result, temporary="inline" in result,
            words=len(result.get("answer", "").split()),
            checks={r["id"]: r["status"] for r in result.get("decision", {}).get("results", [])},
        )
        print(json.dumps(row), flush=True)
        summary.append(row)
        if stop:
            break
    if state:
        handoff = call("compile", **location(state), target="agent")
        if "document" in handoff:
            save(folder, "reader", handoff["document"])
        else:
            stop = stop or handoff.get("error", "Missing handoff")
    save(folder, "session", dict(case=args.case, provider=args.provider, model=args.model,
                                turns=summary, stopped=stop))
    if stop:
        raise SystemExit(stop)
    print("Completed the scripted turns. Inspect the answers, calculations and handoff separately.")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("case", choices=("audio", "city", "physics"))
    p.add_argument("output", type=Path, help="New private directory outside the source tree")
    p.add_argument("--provider", required=True, choices=("claude", "codex", "pi", "mock"))
    p.add_argument("--model")
    interview(p.parse_args())


if __name__ == "__main__":
    main()
