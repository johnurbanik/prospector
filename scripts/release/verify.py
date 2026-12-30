"""Exercise an unpacked release outside its source tree. Never use a real store."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from package import filename

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/grill_me_eval/v3"))
from check_binary import invoke


def verify(system, folder):
    archive = ROOT / "dist" / filename(system)
    expected = (archive.parent / "SHA256SUMS").read_text("ascii").splitlines()
    assert f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}" in expected
    app = folder / "New installation"
    app.mkdir()
    if system.startswith("macos"):
        subprocess.run(["ditto", "-xk", archive, app], check=True)
    else:
        shutil.unpack_archive(archive, app)
    name = "prospector.exe" if os.name == "nt" else "prospector"
    exe = app / name
    if system.startswith("macos") and os.environ.get("GITHUB_REF_TYPE") == "tag":
        subprocess.run(["codesign", "--verify", "--strict", exe], check=True)
        subprocess.run(["spctl", "--assess", "--type", "execute", "-vv", exe], check=True)
    assert os.access(exe, os.X_OK)
    clean = folder / "Néw store"
    request = json.loads((app / "examples/city.json").read_text("utf-8"))
    assert invoke(exe, clean, "list")["workspaces"] == []
    fresh = invoke(exe, clean, "decide", **request)
    assert fresh["revision"] == 1
    env = dict(os.environ, PROSPECTOR_WORKSPACES=str(clean))
    packs = subprocess.check_output([exe, "domains"], cwd=folder, env=env, timeout=20)
    assert b"hardware-design" in packs and b"research" in packs
    for args in [["studio", "--help"], ["doctor", "--help"]]:
        subprocess.run([exe, *args], check=True, cwd=folder, env=env, timeout=20)

    previous = ROOT / "previous/target/release" / name
    store = folder / "Upgraded store"
    old = invoke(previous, store, "decide", **request)
    identity = dict(workspace_id=old["workspace_id"])
    committed = invoke(previous, store, "commit", **identity, revision=1,
                       operation_id="commit-old", patch={"commitment": "Keep history"})
    saved = store / old["workspace_id"] / "state.json"
    before = saved.read_bytes()
    assert invoke(exe, store, "get", **identity)["revision"] == committed["revision"] == 2
    assert saved.read_bytes() == before
    updated = invoke(exe, store, "undo", **identity, revision=2, operation_id="restore")
    assert updated["revision"] == 3 and not updated["decision"].get("commitment")
    after = saved.read_bytes()
    exe.unlink()
    assert saved.read_bytes() == after
    print("Verified fresh install, upgrade with reversible history and binary removal", system)


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Assertions are required")
    with TemporaryDirectory(prefix="Release test ") as tmp:
        verify(sys.argv[1], Path(tmp))
