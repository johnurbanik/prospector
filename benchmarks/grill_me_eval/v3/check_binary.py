"""Exercise a built client, agent reader and portable import in separate stores."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tomllib
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[3]


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def invoke(binary, directory, action, **fields):
    cmd = [binary, "decision", action, "--json", "-"]
    env = dict(os.environ, PROSPECTOR_WORKSPACES=str(directory))
    # Fail closed if a supposedly local table ever falls through to a provider.
    env["PATH"] = str(directory.parent / "no-provider-executables")
    payload = json.dumps({"version": 1, **fields})
    run = subprocess.run(cmd, input=payload, capture_output=True, text=True, encoding="utf-8",
                         cwd=directory.parent, env=env, timeout=20)
    if run.returncode:
        raise RuntimeError(f"{action} failed {run.stdout} {run.stderr}")
    return json.loads(run.stdout)


def validate(name, document):
    from jsonschema import validators
    schema = load(ROOT / "schemas" / (name + ".schema.json"))
    cls = validators.validator_for(schema)
    cls.check_schema(schema)
    cls(schema).validate(document)


def write_case(folder, name, agent):
    if folder:
        with (folder / f"{name}.json").open("x", encoding="utf-8") as f:
            json.dump(agent, f, ensure_ascii=False, indent=2)
            f.write("\n")


def check(binary, directory, case, schemas, folder):
    original = directory / "original"
    reader = directory / "reader"
    patch = load(ROOT / "examples" / "decisions" / (case + ".json"))["patch"]
    state = invoke(binary, original, "decide", operation_id=case, patch=patch)
    workspace = state["workspace_id"]

    def action(op, **fields):
        return invoke(binary, original, op, workspace_id=workspace, revision=state["revision"],
                      operation_id=f"{case}-{op}", **fields)

    if case == "audio":
        state = action("commit", patch={"commitment": "Guarantee continuous capture"})
        state = action("decide", text="The actual limit is 32 MiB.", provider="disabled")
        assert state["decision"]["status"] == "needs_review"
        assert state["decision"]["results"][0]["detail"]["gap"] == 3148800
    elif case == "city":
        preview = action("decide", text="What if we had 29 ms?", provider="disabled")
        assert preview["decision"]["results"][3]["detail"]["margin"] == 0
        assert action("get")["decision"] == state["decision"]
        state = action("adopt", preview=preview["preview"])
    elif case == "study":
        state = action("withdraw", patch={"withdraw": ["long-512"]})
        assert state["decision"]["results"][0]["status"] == "unresolved"

    agent = action("compile", target="agent")["document"]
    portable = action("compile", target="portable")["document"]
    if schemas:
        validate("agent-bundle", agent)
        validate("decision-handoff", agent)
        validate("portable", portable)
        validate("prospect-graph", portable["graph"])
    write_case(folder, case, agent)
    assert agent["format"] == "prospector.decision.v1"
    assert agent["acceptance"][0]["decision_id"] == agent["focus"]
    assert agent["acceptance"][0]["reversal_conditions"]
    assert agent["decisions"][0] == state["decision"]
    assert agent["replay"]
    if case == "city":
        assert agent["adopted_inputs"] == ["latency"]
        assert next(f for f in agent["facts"] if f["id"] == "latency")["value"] == 29
    for item in agent["replay"]:
        rerun = invoke(binary, reader, **item["request"])["result"]
        decision = next(d for d in agent["decisions"] if d["id"] == item["decision_id"])
        saved = next(c for c in decision["results"] if c["id"] == item["check_id"])
        for key in ("status", "summary", "detail", "coverage", "limitations"):
            assert saved.get(key) == rerun.get(key), (case, key, saved.get(key), rerun.get(key))
    assert not invoke(binary, reader, "list")["workspaces"]
    copy = invoke(binary, reader, "import", legacy=portable, operation_id=case + "-copy")
    assert copy["workspace_id"] != workspace
    fresh = invoke(binary, reader, "get", workspace_id=copy["workspace_id"])
    for key in ("focus", "revision", "answer", "decision", "facts", "changes"):
        assert fresh[key] == state[key], (case, key)
    assert action("get")["decision"] == state["decision"]
    print(f"{case}: {len(agent['replay'])} replayed checks, revision {fresh['revision']} preserved")


def graph_case():
    path = Path(__file__).with_name("pipeline.toml")
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    units = ["KiB", "us", "mW"]
    borders = [dict(id=k, label=k, ceiling=cap, unit=unit, hard_limit=True)
               for k, cap, unit in zip(data["columns"][1:], (220, 200, 240), units, strict=True)]
    stages = data["stages"]
    groups = {name: stage for stage, options in stages.items() for name in options}
    exclusions = [dict(dim_a=groups[a], opt_a=a, dim_b=groups[b], opt_b=b,
                       layer="empirical", reason="Excluded part pair") for a, b in data["excluded"]]
    costs = [dict(dimension=key, option=part, border_id=b["id"], lower=v, upper=v)
             for key, options in stages.items() for part, row in options.items()
             for v, b in zip(row[1:], borders, strict=True)]
    graph = dict(id="sky", title="Planetarium", resource_borders=borders,
                 morphology=dict(dimensions=[dict(id=k, label=k, options=list(v))
                                             for k, v in stages.items()], incompatibilities=exclusions),
                 morphology_commitments=dict(option_costs=costs))
    patch = dict(objective="What is the first feasible RAM ceiling with all other limits fixed?",
                 scope="One part per stage. Exact additive costs, subject to excluded pairs.",
                 joint=dict(border_id="ram", resolution=1))
    return dict(graph=graph, patch=patch)


def check_models(binary, directory, schemas, folder):
    openings = load(Path(__file__).with_name("openings.json"))
    for name in ("dome-certain", "dome-open", "ring-certain", "ring-open",
                 "tent-certain", "tent-open", "tent-irrelevant", "coupled"):
        root = directory / name
        if name == "coupled":
            fields = graph_case()
        else:
            fields = dict(provider="codex", text=openings[name])
        start = invoke(binary, root, "decide", operation_id=name, **fields)
        workspace = start["workspace_id"]
        source = start["decision"]
        agent = invoke(binary, root, "compile", workspace_id=workspace, target="agent")["document"]
        portable = invoke(binary, root, "compile", workspace_id=workspace, target="portable")["document"]
        if schemas:
            validate("agent-bundle", agent)
            validate("decision-handoff", agent)
            validate("portable", portable)
            validate("prospect-graph", portable["graph"])
        copy = invoke(binary, root, "import", operation_id=name + "-copy", legacy=portable)
        assert copy["decision"] == source
        request = agent["replay"][0]["request"]
        replay = invoke(binary, directory / "reader", **request)["result"]
        if name == "coupled":
            assert source["witness"] == replay
            assert replay["independent_minimum"] == 223
            assert replay["passing_ceiling"] == 274 and replay["nearest_failing_ceiling"] == 273
        else:
            assert source["comparison"] == replay
            if name == "dome-open":
                assert all(x in replay["summary"] for x in ("438 KiB", "422 KiB", "9 us"))
            if name == "tent-irrelevant":
                assert source["selection"]["stop"]
        write_case(folder, name, agent)
        print(f"{name}: comparison replayed and portable model preserved")


def check_experiment(binary, directory, schemas):
    root = directory / "run"
    base = invoke(binary, root, "create", operation_id="test-queue", text="Will items drop?")
    identity = dict(workspace_id=base["workspace_id"])
    prepared = invoke(binary, root, "policy", **identity, revision=base["revision"],
                      operation_id="on", policy=dict(enabled=True, require_approval=True))
    proposed = dict(purpose="Do eight slots suffice for two bursts?", expected_cost="8 ticks",
                    outcomes=[dict(label="Drops", effect="Increase throughput"),
                              dict(label="No drops", effect="Use this trace as the regression test")],
                    input=dict(backend="numerical", spec=dict(kind="queue", arrivals=[8, 8, 1, 1],
                                                              service_per_tick=4, capacity=8, repeats=2)))
    pending = invoke(binary, root, "experiment", **identity, revision=prepared["revision"],
                     operation_id="request", experiment=proposed)
    job = pending["experiments"]["jobs"][0]
    assert job["status"] == "pending" and job["result"] is None
    done = invoke(binary, root, "approve", **identity, revision=pending["revision"],
                  operation_id="authorize", job_id=job["id"])
    metrics = done["experiments"]["jobs"][0]["result"]["value"]["metrics"]
    assert (metrics["arrivals"], metrics["served"], metrics["dropped"], metrics["final_backlog"]) == (36, 32, 2, 2)
    assert metrics["first_overflow_tick"] == 6
    portable = invoke(binary, root, "compile", **identity, target="portable")["document"]
    reader = directory / "history"
    reopened = invoke(binary, reader, "import", operation_id="read-run", legacy=portable)
    assert not reopened["experiments"]["settings"]["enabled"]
    assert reopened["experiments"]["jobs"] == []
    agent = invoke(binary, reader, "compile", workspace_id=reopened["workspace_id"], target="agent")["document"]
    record = agent["experiment_history"][0]
    assert record["result"]["metrics"] == metrics and record["verification"] == "host_unverified"
    assert record["method"] == proposed["input"]
    if schemas:
        validate("decision-handoff", agent)
        validate("portable", portable)
    print("queue: explicit approval, eight ticks, import retained an inert report")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--schemas", action="store_true", help="also check JSON Schemas with jsonschema")
    parser.add_argument("--readers", type=Path, help="new directory for synthetic handoffs")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Run without -O so the comparisons execute.")
    if args.readers:
        args.readers.mkdir(parents=True)
    for case in ("city", "audio", "study"):
        with TemporaryDirectory() as tmp:
            check(args.binary.resolve(strict=True), Path(tmp), case, args.schemas, args.readers)
    with TemporaryDirectory() as tmp:
        check_models(args.binary.resolve(strict=True), Path(tmp), args.schemas, args.readers)
        check_experiment(args.binary.resolve(strict=True), Path(tmp), args.schemas)


if __name__ == "__main__":
    main()
