"""Optional Playwright / Chromium test against disposable loopback data only."""
import datetime
import json
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright


def verify(page, binary, root, live):
    token = secrets.token_hex(32)
    auth = root / "auth"
    auth.touch(mode=0o600)
    auth.write_text(token)
    source = root / "input"
    source.write_text("")
    if live:
        command = ["serve", "--claude", "input", "--scrape-token-file", "auth"]
    else:
        day = datetime.datetime.now(datetime.timezone.utc).date()
        period = ["--since", str(day - datetime.timedelta(days=30)),
                  "--until", str(day + datetime.timedelta(days=1)),
                  "--workloads", "--account", "demo", "--key-file", "demo.key", "--prices", "prices.toml"]
        command = ["api", "--token-file", "auth", *period]
        expected = json.loads(subprocess.check_output([binary, "report", "--daily", *period], cwd=root))
        assert expected["total"]["tokens"] == 33511
    with subprocess.Popen([binary, *command, "--dashboard", "--port", "0"], cwd=root,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            address = urlsplit(server.stdout.readline().strip())
            assert address.hostname == "127.0.0.1"
            page.goto("http://" + address.netloc + "/")
            page.locator("#secret").fill(token)
            page.keyboard.press("Enter")
            page.locator("#workspace").wait_for()
            assert page.locator("#secret").get_attribute("autocomplete") == "one-time-code"
            assert not page.locator("#secret").input_value()
            if live:
                row = {"type": "assistant", "requestId": "PRIVATE", "message": {
                    "id": "PRIVATE", "model": "demo", "usage": {"output_tokens": 80}}}
                with source.open("a") as out:
                    print(json.dumps(row), file=out)
                page.locator("td").filter(has_text="80").first.wait_for(timeout=12000)
            else:
                endpoint = "**/api/v1/usage/daily"
                for status in (429, 503):
                    page.route(endpoint, lambda route: route.fulfill(status=status), times=1)
                    page.locator("#refresh").click()
                    page.get_by_text("Last data may be stale.", exact=False).wait_for(timeout=3000)
                    assert page.locator("#workspace").is_visible()
                    with page.expect_response(endpoint) as response:
                        page.locator("#refresh").click()
                    assert response.value.status == 200
                    page.locator("#status").wait_for(state="hidden")
                assert page.locator(".stat b").first.text_content() == "33,511"
                for width in [360, 1280]:
                    page.set_viewport_size({"width": width, "height": 820})
                    page.locator("#theme").click()
                    for view in ["Usage", "Workloads", "Models", "Costs", "System", "Overview"]:
                        page.get_by_role("button", name=view, exact=True).click()
                        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                page.locator(".chart button").last.focus()
                page.keyboard.press("Enter")
                assert page.locator("#from").input_value() == str(day)
                page.locator("#reset").click()
                with page.expect_download() as event:
                    page.locator("#download").click()
                assert json.loads(event.value.path().read_text()) == expected
            if not live:
                page.locator("#model").select_option("gpt-5")
                page.locator("#agent").select_option("claude")
                page.get_by_text("No matching usage").wait_for()
                page.locator("#reset").click()
                page.get_by_role("button", name="Workloads").click()
                assert "Model" in page.locator("th").all_text_contents()
                assert "Unknown" in page.locator("#content").text_content()
                page.locator("#agent").select_option("claude")
                model = "claude-sonnet-4-6"
                event = {"type": "assistant", "requestId": "new", "timestamp": str(day) + "T00:00:00Z",
                         "message": {"id": "new", "model": model, "usage": {"output_tokens": 42}}}
                (root / "extra").write_text(json.dumps(event) + "\n")
                subprocess.run([binary, "import", "--account", "demo", "--key-file", "demo.key",
                                "--claude", "extra"], cwd=root, check=True, stdout=subprocess.DEVNULL)
                with page.expect_response("**/api/v1/usage/daily"):
                    page.locator("#refresh").click()
                page.get_by_text("32,442", exact=True).wait_for(timeout=3000)
                assert page.locator("#agent").input_value() == "claude"
                assert model in page.locator("#model option").all_text_contents()
                page.locator("#model").select_option(model)
                assert page.locator(".stat b").first.text_content() == "42"
            page.locator("#lock").click()
            assert not page.locator("#workspace").is_visible()
            assert not page.locator("#content").text_content()
            assert not page.evaluate("localStorage.length + sessionStorage.length")
        finally:
            server.terminate()
            server.wait(timeout=5)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as driver:
        executable = Path(sys.argv[1]).resolve()
        work = Path(tmp) / "sample"
        subprocess.run([executable, "demo", "--directory", work], check=True)
        browser = (driver.firefox if "--firefox" in sys.argv else driver.chromium).launch()
        tab = browser.new_page()
        errors = []
        tab.on("pageerror", lambda error: errors.append(error.name))
        tab.on("request", lambda r: errors.append("external") if urlsplit(r.url).hostname != "127.0.0.1" else None)
        for mode in [False, True]:
            verify(tab, executable, work, mode)
        browser.close()
        assert not errors, errors
        print("Dashboard matched CLI history, downloaded report and fresh live activity.")
