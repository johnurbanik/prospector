"""Check the skill examples and isolate revision behavior without a model."""
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "benchmarks/grill_me_eval/v3"))
from check_binary import invoke


def probe(binary, folder):
    def call(action, **fields):
        return invoke(binary, folder / "store", action, **fields)

    def mcp(action, **fields):
        params = {"name": "prospect_decision", "arguments": {"action": action, **fields}}
        message = dict(jsonrpc="2.0", method="tools/call", id=42, params=params)
        env = dict(os.environ, PROSPECTOR_WORKSPACES=str(folder / "store"),
                   PATH=str(folder / "no-provider-executables"))
        run = subprocess.run([binary, "mcp"], input=json.dumps(message) + "\n", env=env,
                             capture_output=True, encoding="utf8", cwd=folder, check=True, timeout=20)
        reply = json.loads(run.stdout)["result"]
        assert not reply["isError"], reply
        assert json.loads(reply["content"][0]["text"]) == reply["structuredContent"]
        return reply["structuredContent"]

    guide = (ROOT / "skills/prospector/MODELS.md").read_text("utf8")
    examples = [json.loads(s) for s in re.findall(r"```json\n(.*?)\n```", guide, re.S)]
    checks = next(x for x in examples if "checks" in x)
    branches = next(x for x in examples if "contingencies" in x)
    question = next(x for x in examples if "owners" in x)
    text = "Can 3 files at 8 MiB each plus a 2 MiB reserve fit in a 24 MiB budget?"
    trial = call("model", text=text)
    assert mcp("model", text=text) == trial
    assert trial["matched"] and not trial["saved"]
    assert trial["checks"][0]["detail"]["gap"] == 2 * 1024**2
    assert not call("model", text="Can this fit if some files grow?")["matched"]
    assert not list((folder / "store").glob("*"))
    initial = call("decide", text=text, provider="codex", operation_id="model")
    assert initial["decision"]["results"][0]["status"] == "failed"
    limit = dict(trial["patch"]["facts"][-1], value=27, quote="27 MiB", text="New limit")
    fixed = call("correct", workspace_id=initial["workspace_id"], revision=initial["revision"],
                 operation_id="raise", patch={"facts": [limit]})
    assert fixed["decision"]["results"][0]["status"] == "met"
    print("Local model, guarded miss and correction passed")

    menu = dict(evidence="exact_additive", units=["KiB"], caps=[4], fixed=[0],
                target="KiB", groups=[{"basic": [4], "full": [6]}], banned=[], locked=[])
    receipt = call("compare", menu=menu)["result"]["verification"]
    assert receipt["examined"] == 2 and receipt["better_alternative_found"] is False
    print("Independent menu verification passed")

    uncertain = dict(checks["facts"][0], text="Peak buffer allocation", kind="assumption",
                     quality="unknown", value=None)
    gap = dict(objective="Allocate buffer", checks=checks["checks"],
               facts=[uncertain, checks["facts"][1]], **branches)
    pending = call("decide", operation_id="pending", patch=gap)
    workspace = pending["workspace_id"]
    assert len(pending["investigation"]["outcomes"]) == 2
    project = folder / "project"
    project.mkdir()
    files = ["current.txt", "old.txt"]
    for name, peak in zip(files, [7, 10]):
        (project / name).write_text(f"Results\nPeak buffer allocation = {peak} MiB\n", "utf8")
    ready = call("settings", workspace_id=workspace, revision=pending["revision"],
                 operation_id="root", settings={"root": str(project)})
    result = call("investigate", workspace_id=workspace, revision=ready["revision"], files=files)
    assert mcp("investigate", workspace_id=workspace, files=files) == result
    assert not result["saved"] and len(result["matches"]) == 2
    for hit, name in zip(result["matches"], files):
        assert hit["file"] == name and hit["first"] == hit["last"] == 2
        assert hit["quote"] == (project / name).read_text("utf8").splitlines()[1]
        assert hit["digest"] in hit["source"]
    try:
        call("investigate", workspace_id=workspace, files=["../project/current.txt"])
    except RuntimeError:
        pass
    else:
        raise AssertionError("Accepted a parent path")
    assert call("get", workspace_id=workspace)["revision"] == ready["revision"]
    print("Conflicting local evidence, path rejection and read-only search passed")

    fork = call("decide", operation_id="owner", patch={"objective": "Who can release?", **question})
    action = fork["decision"]["selection"]["action"]
    assert action["kind"] == "ask" and len(action["outcomes"]) == 2
    print("Owner fork has two distinct consequences")

    for explicit in (False, True):
        patch = dict(objective="Allocate buffer", **checks)
        if explicit:
            patch.update(branches)
        else:
            patch["reasoning"] = {"alternatives": ["Use the full buffer.", "Pause admissions."]}
        state = call("decide", operation_id=f"buffer-{explicit}", patch=patch)
        before = state["decision"]
        assert before["results"][0]["status"] == "failed"
        fact = dict(checks["facts"][0], value=7, quote="7 MiB peak")
        changed = call("correct", workspace_id=state["workspace_id"], revision=state["revision"],
                       operation_id="adjust", patch={"facts": [fact]})["decision"]
        assert changed["results"][0]["status"] == "met"
        print("Branch mapping", explicit, "before", before.get("recommendation"),
              "after", changed.get("recommendation"))
        if explicit:
            indexed = {b["when"]["fits"]: b["recommendation"] for b in branches["contingencies"]}
            assert before["recommendation"] == indexed["failed"]
            assert changed["recommendation"] == indexed["met"]
        else:
            assert not changed.get("recommendation")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    with TemporaryDirectory() as directory:
        probe(Path(sys.argv[1]).resolve(), Path(directory))
