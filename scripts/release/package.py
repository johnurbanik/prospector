"""Package the native release and derive a tap formula from the actual bytes."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[2]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"]
SYSTEMS = ("linux-x64", "linux-arm64", "macos-arm64", "macos-x64", "windows-x64")


def filename(system):
    ext = ".tar.gz" if system.startswith("linux") else ".zip"
    return f"prospector-{VERSION}-{system}{ext}"


def package(system, dist):
    stage = dist.parent / "staging"
    stage.mkdir()
    binary = "prospector.exe" if system.startswith("windows") else "prospector"
    shutil.copy2(ROOT / "target/release" / binary, stage / binary)
    shutil.copy2(ROOT / "LICENSE", stage)
    shutil.copy2(ROOT / "docs/INSTALL.md", stage)
    shutil.copytree(ROOT / "examples/decisions", stage / "examples")
    archive = dist / filename(system)
    if system.startswith("macos"):
        subprocess.run(["ditto", "-c", "-k", "--norsrc", stage, archive], check=True)
    elif system.startswith("linux"):
        with tarfile.open(archive, "w:gz") as tar:
            for path in sorted(stage.iterdir()):
                tar.add(path, arcname=path.name)
    else:
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
            for path in sorted(stage.rglob("*")):
                if path.is_file():
                    z.write(path, path.relative_to(stage).as_posix())


def assemble(dist):
    checksums = {}
    for system in SYSTEMS:
        path = dist / filename(system)
        checksums[path.name] = hashlib.sha256(path.read_bytes()).hexdigest()
    formula = [
        "class Prospector < Formula",
        '  desc "Local decision workspace with CLI, browser Studio and MCP"',
        '  homepage "https://github.com/johnurbanik/prospector"',
        f'  version "{VERSION}"',
        '  license "MIT"',
    ]
    base = f"https://github.com/johnurbanik/prospector/releases/download/v{VERSION}"
    for platform in ("macos", "linux"):
        formula.extend(["", f"  on_{platform} do"])
        for arch, ruby in (("arm64", "arm"), ("x64", "intel")):
            name = filename(f"{platform}-{arch}")
            formula.extend([
                f"    on_{ruby} do",
                f'      url "{base}/{name}"',
                f'      sha256 "{checksums[name]}"',
                "    end",
            ])
        formula.append("  end")
    formula.extend([
        "",
        "  def install",
        '    bin.install "prospector"',
        '    pkgshare.install "examples"',
        "  end",
        "",
        "  test do",
        '    assert_match "hardware-design", shell_output("#{bin}/prospector domains")',
        "  end",
        "end",
    ])
    (dist / "prospector.rb").write_text("\n".join(formula) + "\n", encoding="utf-8")
    (dist / "SHA256SUMS").write_text(
        "".join(f"{value}  {name}\n" for name, value in sorted(checksums.items())), encoding="ascii"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["assemble", *SYSTEMS])
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+", VERSION):
        parser.error("Use a stable x.y.z workspace version")
    if os.environ.get("GITHUB_REF_TYPE") == "tag" and os.environ["GITHUB_REF_NAME"] != f"v{VERSION}":
        parser.error("The release tag must equal v plus the workspace version")
    output = Path("dist").resolve()
    output.mkdir(exist_ok=True)
    if args.command == "assemble":
        assemble(output)
    else:
        package(args.command, output)
