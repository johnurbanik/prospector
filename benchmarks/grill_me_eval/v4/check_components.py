"""Check the skill examples and isolate revision behavior without a model."""
import json
import re
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "benchmarks/grill_me_eval/v3"))
from check_binary import invoke


def probe(binary, folder):
    def call(action, **fields):
        return invoke(binary, folder / "store", action, **fields)

    guide = (ROOT / "skills/prospector/MODELS.md").read_text("utf8")
    examples = [json.loads(s) for s in re.findall(r"```json\n(.*?)\n```", guide, re.S)]
    checks = next(x for x in examples if "checks" in x)
    branches = next(x for x in examples if "contingencies" in x)
    question = next(x for x in examples if "owners" in x)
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
