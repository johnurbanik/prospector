"""Install the generated formula on a disposable Homebrew runner before publication."""
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from package import VERSION


def brew(*args):
    subprocess.run(["brew", *args], check=True, env=dict(os.environ, HOMEBREW_NO_AUTO_UPDATE="1"))


with TemporaryDirectory() as tmp:
    # Use the exact release archives, without requiring them to be public yet.
    dist = Path("dist").resolve()
    source = (dist / "prospector.rb").read_text("utf-8")
    remote = f"https://github.com/johnurbanik/prospector/releases/download/v{VERSION}"
    if source.count(remote) != 4:
        raise ValueError("Expected one URL for each platform")
    tap = Path(tmp) / "Formula"
    tap.mkdir()
    (tap / "prospector.rb").write_text(source.replace(remote, dist.as_uri()), encoding="utf-8")
    for args in [["init", "-q"], ["add", "Formula"], ["-c", "user.name=CI", "-c",
                 "user.email=ci@example.invalid", "commit", "-qm", "Exercise generated formula"]]:
        subprocess.run(["git", *args], cwd=tmp, check=True)
    brew("tap", "local/prospector", tmp)
    brew("install", "local/prospector/prospector")
    brew("test", "local/prospector/prospector")
    brew("uninstall", "local/prospector/prospector")
    brew("untap", "local/prospector")
