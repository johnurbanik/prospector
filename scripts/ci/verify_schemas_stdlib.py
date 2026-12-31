"""Stdlib-only JSON Schema Draft 2020-12 subset validator for Prospector schemas.

Validates all 4 schemas in `schemas/` plus real compiled outputs (`portable`, `agent`,
`prospect-graph`, and dated-conflict provenance fields) without external pip packages.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/grill_me_eval/v3"))
from check_binary import invoke, load  # noqa: E402


def check_type(val: Any, expected: str) -> bool:
    if expected == "object":
        return isinstance(val, dict)
    if expected == "array":
        return isinstance(val, list)
    if expected == "string":
        return isinstance(val, str)
    if expected == "integer":
        return isinstance(val, int) and not isinstance(val, bool)
    if expected == "number":
        return isinstance(val, (int, float)) and not isinstance(val, bool)
    if expected == "boolean":
        return isinstance(val, bool)
    if expected == "null":
        return val is None
    raise ValueError(f"Unsupported type: {expected}")


def validate(schema: dict[str, Any], instance: Any, root: dict[str, Any], path: str = "$") -> list[str]:
    errs: list[str] = []
    if "$ref" in schema:
        ref = schema["$ref"]
        if ref.startswith("#/"):
            target = root
            for part in ref[2:].split("/"):
                target = target[part]
            return validate(target, instance, root, path)
        return errs

    if "const" in schema and instance != schema["const"]:
        errs.append(f"{path}: expected const {schema['const']!r}, got {instance!r}")
    if "enum" in schema and instance not in schema["enum"]:
        errs.append(f"{path}: {instance!r} not in enum {schema['enum']!r}")
    if "type" in schema:
        t = schema["type"]
        types = t if isinstance(t, list) else [t]
        if not any(check_type(instance, et) for et in types):
            errs.append(f"{path}: expected type {t}, got {type(instance).__name__} ({instance!r})")
            return errs

    if isinstance(instance, str):
        if "minLength" in schema and len(instance) < schema["minLength"]:
            errs.append(f"{path}: length {len(instance)} < minLength {schema['minLength']}")
        if "pattern" in schema and re.search(schema["pattern"], instance) is None:
            errs.append(f"{path}: {instance!r} does not match pattern {schema['pattern']!r}")

    if isinstance(instance, (int, float)) and not isinstance(instance, bool):
        if "minimum" in schema and instance < schema["minimum"]:
            errs.append(f"{path}: {instance} < minimum {schema['minimum']}")

    if isinstance(instance, list):
        if "minItems" in schema and len(instance) < schema["minItems"]:
            errs.append(f"{path}: len {len(instance)} < minItems {schema['minItems']}")
        if schema.get("uniqueItems"):
            seen = [json.dumps(x, sort_keys=True) for x in instance]
            if len(seen) != len(set(seen)):
                errs.append(f"{path}: duplicate items violate uniqueItems")
        if "items" in schema and isinstance(schema["items"], dict):
            for idx, item in enumerate(instance):
                errs.extend(validate(schema["items"], item, root, f"{path}[{idx}]"))

    if isinstance(instance, dict):
        if "minProperties" in schema and len(instance) < schema["minProperties"]:
            errs.append(f"{path}: {len(instance)} properties < minProperties {schema['minProperties']}")
        for req in schema.get("required", []):
            if req not in instance:
                errs.append(f"{path}: missing required key {req!r}")
        props = schema.get("properties", {})
        addl = schema.get("additionalProperties", True)
        for k, v in instance.items():
            if k in props:
                errs.extend(validate(props[k], v, root, f"{path}.{k}"))
            elif addl is False:
                errs.append(f"{path}: unexpected additionalProperty {k!r}")
            elif isinstance(addl, dict):
                errs.extend(validate(addl, v, root, f"{path}.{k}"))
        if "if" in schema:
            if not validate(schema["if"], instance, root, path):
                if "then" in schema:
                    errs.extend(validate(schema["then"], instance, root, path))
            elif "else" in schema:
                errs.extend(validate(schema["else"], instance, root, path))

    if "oneOf" in schema:
        matches = sum(1 for sub in schema["oneOf"] if not validate(sub, instance, root, path))
        if matches != 1:
            errs.append(f"{path}: matched {matches} branches of oneOf (expected 1)")
    if "anyOf" in schema:
        if not any(not validate(sub, instance, root, path) for sub in schema["anyOf"]):
            errs.append(f"{path}: matched 0 branches of anyOf")
    if "allOf" in schema:
        for sub in schema["allOf"]:
            errs.extend(validate(sub, instance, root, path))

    return errs


def verify_all(binary: Path) -> None:
    schemas = {}
    for name in ("agent-bundle", "decision-handoff", "portable", "prospect-graph"):
        path = ROOT / "schemas" / f"{name}.schema.json"
        doc = load(path)
        if "$schema" in doc:
            assert doc["$schema"] == "https://json-schema.org/draft/2020-12/schema", path
        schemas[name] = doc

    with TemporaryDirectory(prefix="schema-verify-") as tmp:
        root = Path(tmp)
        # 1. Standard examples (audio, city, study)
        for case in ("audio", "city", "study"):
            store = root / case
            patch = load(ROOT / "examples" / "decisions" / f"{case}.json")["patch"]
            state = invoke(binary, store, "decide", operation_id=case, patch=patch)
            ws = state["workspace_id"]
            agent = invoke(binary, store, "compile", workspace_id=ws, target="agent")["document"]
            portable = invoke(binary, store, "compile", workspace_id=ws, target="portable")["document"]
            for sname, payload in [
                ("agent-bundle", agent),
                ("decision-handoff", agent),
                ("portable", portable),
                ("prospect-graph", portable["graph"]),
            ]:
                errs = validate(schemas[sname], payload, schemas[sname])
                assert not errs, f"{case}/{sname} schema errors: {errs[:5]}"

        # 2. Dated provenance + active conflict + supersedes + experiment_history
        store = root / "dated_conflict"
        first = invoke(
            binary,
            store,
            "decide",
            operation_id="dated-1",
            patch={
                "objective": "Verify radiator capacity",
                "recommendation": "Use baseline radiator.",
                "facts": [
                    {
                        "id": "rad_old",
                        "text": "Old datasheet",
                        "value": 200,
                        "unit": "W",
                        "quality": "exact",
                        "source": "Rev A",
                        "quote": "200 W",
                        "as_of": "2025-11-01",
                    },
                    {
                        "id": "rad_spec",
                        "text": "Updated datasheet",
                        "value": 180,
                        "unit": "W",
                        "quality": "exact",
                        "source": "Rev B",
                        "quote": "180 W",
                        "as_of": "2026-01-15",
                        "supersedes": "rad_old",
                        "conflicts_with": ["rad_bench"],
                    },
                    {
                        "id": "rad_bench",
                        "text": "Bench test",
                        "value": 145,
                        "unit": "W",
                        "quality": "exact",
                        "source": "Cryo 44",
                        "quote": "145 W",
                        "as_of": "2026-06-03",
                        "conflicts_with": ["rad_spec"],
                    },
                ],
            },
        )
        ws = first["workspace_id"]
        agent = invoke(binary, store, "compile", workspace_id=ws, target="agent")["document"]
        portable = invoke(binary, store, "compile", workspace_id=ws, target="portable")["document"]
        for sname, payload in [
            ("agent-bundle", agent),
            ("decision-handoff", agent),
            ("portable", portable),
            ("prospect-graph", portable["graph"]),
        ]:
            errs = validate(schemas[sname], payload, schemas[sname])
            assert not errs, f"dated_conflict/{sname} schema errors: {errs[:5]}"
        # Negative check: invalid as_of format must be caught by our schema!
        bad_agent = json.loads(json.dumps(agent))
        bad_agent["facts"][0]["as_of"] = "not-a-date"
        bad_errs = validate(schemas["decision-handoff"], bad_agent, schemas["decision-handoff"])
        assert bad_errs, "Expected invalid as_of date to fail decision-handoff schema"

    print("All 4 JSON Schemas verified across audio, city, study, and dated-conflict outputs (including negative as_of check).")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python scripts/ci/verify_schemas_stdlib.py <prospector-bin>")
    verify_all(Path(sys.argv[1]).resolve())
