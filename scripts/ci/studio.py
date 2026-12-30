"""Replay a real Studio interaction on a native release binary. No provider access."""
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

from native import COMMITMENT, RELEASE, invoke, start_city


def journey(browser, url, path, store):
    page = browser.new_page(viewport={"width": 1366, "height": 875})
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(url)
    expect(page.locator("#start")).to_be_visible()
    page.select_option("#provider", "mock")
    page.set_input_files("#importFile", path)

    def revision(value):
        expect(page.locator("#storage")).to_contain_text(f"Revision {value}")
        workspace = parse_qs(urlsplit(page.url).query)["workspace"][0]
        live = invoke(RELEASE, store, "get", workspace_id=workspace)
        assert live["revision"] == value
        return live["decision"]

    revision(1)
    page.fill("#reply", "What if we had 29 ms?")
    page.click("#send")
    expect(page.locator("[data-adopt]")).to_be_visible()
    revision(1)
    page.click("[data-adopt]")
    revision(2)
    page.click("#commit")
    page.fill("#editForm [name=value]", COMMITMENT)
    page.click("#save")
    assert revision(3)["status"] == "committed"
    page.fill("#reply", "The actual limit is 25 ms.")
    page.click("#send")
    assert revision(4)["status"] == "needs_review"
    page.click("#changes")
    expect(page.locator("#panel")).to_contain_text("4 ms")
    page.set_viewport_size({"width": 390, "height": 844})
    page.reload()
    assert revision(4)["commitment"] == COMMITMENT
    expect(page.locator("#provider")).to_have_value("mock")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
    page.click("#undo")
    page.click("#confirmUndo")
    assert revision(5)["status"] == "committed"
    page.fill("#reply", "Keep this unfinished thought")
    page.reload()
    revision(5)
    expect(page.locator("#reply")).to_have_value("Keep this unfinished thought")
    page.fill("#reply", "")
    page.click('[data-panel="decision"]')
    page.click("[data-claim]")
    page.fill("#editForm [name=text]", "The first trial will finish on time.")
    page.locator("#editForm [name=checks]").first.check()
    page.click("#save")
    claim = revision(6)["claims"][0]
    page.click("[data-outcome]")
    page.fill("#editForm [name=text]", "The trial ran late.")
    page.select_option("#editForm [name=verdict]", "contradicted")
    page.click("#save")
    observation = revision(7)["outcomes"][-1]
    assert observation["claim_id"] == claim["id"]
    assert observation["verdict"] == "contradicted"
    expect(page.locator("#panel")).to_contain_text("The trial ran late.")
    assert not errors, errors


def test_engine(engine):
    with TemporaryDirectory(prefix="Studio smoke ") as tmp:
        root = Path(tmp)
        src, dest = root / "fixture", root / "workspace"
        city = start_city(src)
        path = root / "city.prospect"
        portable = invoke(RELEASE, src, "compile", workspace_id=city["workspace_id"],
                          target="portable")["document"]
        import json
        path.write_text(json.dumps(portable), encoding="utf-8")
        env = dict(os.environ, PROSPECTOR_WORKSPACES=str(dest), PATH=str(root / "no-providers"))
        with subprocess.Popen([RELEASE, "studio", "--port", "0"], cwd=root, env=env,
                              stdout=subprocess.PIPE, text=True, encoding="utf-8") as process:
            try:
                line = process.stdout.readline().strip()
                match = re.fullmatch(r"Prospector Studio listening on (http://127\.0\.0\.1:\d+/)", line)
                assert match, line
                browser = engine.launch()
                try:
                    journey(browser, match[1], path, dest)
                finally:
                    browser.close()
            finally:
                process.terminate()
            print(f"{engine.name} passed desktop and phone-sized revision checks")


if __name__ == "__main__":
    if not __debug__ or not sys.argv[1:]:
        sys.exit("Provide browser names and enable assertions")
    with sync_playwright() as playwright:
        for name in sys.argv[1:]:
            test_engine(getattr(playwright, name))
