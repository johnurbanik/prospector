"""Verify the actual compiler host and move synthetic decision history across OSes."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/grill_me_eval/v3"))
from check_binary import invoke, load

SUFFIX = ".exe" if os.name == "nt" else ""
RELEASE = Path(os.environ.get("PROSPECTOR_BIN") or (ROOT / "target/release" / ("prospector" + SUFFIX)))
READER = Path(os.environ.get("PROSPECTOR_READER_BIN") or (ROOT / "target/debug" / ("prospector" + SUFFIX)))
TRANSFER = ROOT / "transfer"
COMMITMENT = "Retain all 30 days with inline compression."


def target(os_label):
    if os_label.startswith("ubuntu-"):
        arch = "aarch64" if os_label.endswith("-arm") else "x86_64"
        expected = arch + "-unknown-linux-gnu"
    elif os_label.startswith("macos-"):
        arch = "x86_64" if os_label.endswith("-intel") else "aarch64"
        expected = arch + "-apple-darwin"
    else:
        assert os_label == "windows-2025"
        expected = "x86_64-pc-windows-msvc"
    host = subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
    assert f"host: {expected}" in host, (expected, host)
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as env:
        print(f"BINARY=target/release/prospector{SUFFIX}", file=env)


def start_city(store):
    request = load(ROOT / "examples/decisions/city.json")
    return invoke(RELEASE, store, "decide", **request)


def export(store, os_label):
    # No source checkout, global settings or support files in the working directory.
    for args in [("domains",), ("demo", "--target", "human"), ("demo", "--target", "agent")]:
        subprocess.run([RELEASE, *args], cwd=store.parent, check=True, timeout=30,
                       env=dict(os.environ, PROSPECTOR_WORKSPACES=str(store)))
    state = start_city(store)
    identity = dict(workspace_id=state["workspace_id"])
    preview = invoke(RELEASE, store, "decide", **identity, provider="mock", revision=1,
                     text="What if we had 29 ms?", operation_id="preview")
    assert invoke(RELEASE, store, "get", **identity)["revision"] == 1
    invoke(RELEASE, store, "adopt", **identity, revision=1, operation_id="accept",
           preview=preview["preview"])
    invoke(RELEASE, store, "commit", **identity, revision=2, operation_id="choice",
           patch={"commitment": COMMITMENT})
    changed = invoke(RELEASE, store, "decide", **identity, revision=3, provider="mock",
                     text="The actual limit is 25 ms.", operation_id="correction")
    assert changed["decision"]["status"] == "needs_review"
    doc = invoke(RELEASE, store, "compile", **identity, target="portable")["document"]
    TRANSFER.mkdir(exist_ok=True)
    (TRANSFER / f"{os_label}.prospect").write_text(json.dumps(doc), encoding="utf-8")


def read_all(store):
    files = sorted(TRANSFER.glob("*.prospect"))
    assert len(files) == 9, files
    for path in files:
        copy = invoke(READER, store, "import", legacy=load(path), operation_id=path.stem)
        identity = dict(workspace_id=copy["workspace_id"])
        state = invoke(READER, store, "get", **identity)
        assert state["revision"] == 4
        assert state["decision"]["status"] == "needs_review"
        assert state["decision"]["commitment"] == COMMITMENT
        checks = {r["id"]: r for r in state["decision"]["results"]}
        assert checks["inline-speed"]["detail"]["gap"] == 0.004  # seconds
        packet = invoke(READER, store, "compile", **identity, target="agent")["document"]
        assert len(packet["replay"]) == len(checks) == 4
        for check in packet["replay"]:
            result = invoke(READER, store, **check["request"])["result"]
            saved = checks[check["check_id"]]
            for key in ("status", "summary", "detail", "coverage"):
                assert result.get(key) == saved.get(key), (path.name, key)
        restored = invoke(READER, store, "undo", **identity, revision=4,
                          operation_id=f"restore-{path.stem}")
        assert restored["revision"] == 5 and restored["decision"]["status"] == "committed"
        assert next(r for r in restored["decision"]["results"]
                    if r["id"] == "inline-speed")["detail"]["margin"] == 0
        print(f"Reopened, replayed and restored {path.name}")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Assertions are required")
    with TemporaryDirectory(prefix="Prospector CI ") as tmp:
        workspace = Path(tmp) / "décisions"
        match sys.argv[1:]:
            case ["target", label]:
                target(label)
            case ["export", label]:
                export(workspace, label)
            case ["import"]:
                read_all(workspace)
            case _:
                sys.exit("Expected target LABEL, export LABEL or import")
