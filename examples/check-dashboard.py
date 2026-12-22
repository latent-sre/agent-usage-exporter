"""Optional Playwright check against disposable loopback data only."""
from contextlib import contextmanager
import datetime
import json
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright


@contextmanager
def opened(page, binary, root, command, *, check_login=False):
    token = secrets.token_hex(32)
    auth = root / "auth"
    auth.touch(mode=0o600)
    auth.write_text(token)
    with subprocess.Popen([binary, *command, "--dashboard", "--port", "0"], cwd=root,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            address = urlsplit(server.stdout.readline().strip())
            assert address.hostname == "127.0.0.1"
            page.goto("http://" + address.netloc + "/")
            if check_login:
                verify_login(page, token)
            page.locator("#secret").fill(token)
            page.keyboard.press("Enter")
            page.locator("#workspace").wait_for()
            assert page.locator("#secret").get_attribute("autocomplete") == "one-time-code"
            assert not page.locator("#secret").input_value()
            yield
        finally:
            server.terminate()
            server.wait(timeout=5)


def verify_login(page, token):
    # EasyPrivacy 202612180456 blocks the old first-party XHR path.
    # Keep that policy active while testing the new client.
    page.route("**/api/v1/activity", lambda r: r.abort("blockedbyclient"))
    endpoint = "**/api/v1/usage/live"

    def attempt(value, message):
        page.locator("#secret").fill(value)
        page.keyboard.press("Enter")
        page.locator("#status").filter(has_text=message).wait_for(timeout=3000)
        assert not page.locator("#secret").input_value()
        assert not page.locator("#workspace").is_visible()
        assert not page.locator("#lock").is_visible()
        assert token not in page.locator("body").text_content()

    attempt("x" * 64, "Access denied")
    attempt("x" * 32 + "\u200b", "visible ASCII")
    page.route(endpoint, lambda r: r.abort("blockedbyclient"), times=1)
    attempt(token, "Could not reach")
    # Valid JSON with missing required fields also stays locked.
    page.route(endpoint, lambda r: r.fulfill(json=dict(readers={}, meters=[], tokens=[])), times=1)
    attempt(token, "Invalid response")
    page.route(endpoint, lambda r: r.fulfill(status=503, body="PRIVATE"), times=1)
    attempt(token, "HTTP 503")
    assert "PRIVATE" not in page.locator("#status").text_content()
    page.route(endpoint, lambda r: r.fulfill(status=200, body="<html>PRIVATE</html>"), times=1)
    attempt(token, "Invalid response")
    assert "PRIVATE" not in page.locator("#status").text_content()


def verify(page, binary, root, live):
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
        cli = json.loads(subprocess.check_output([binary, "report", "--daily", *period], cwd=root))
    with opened(page, binary, root, command, check_login=live):
        if live:
            assert page.locator(".stat b").all_text_contents()[:2] == ["Unknown", "Unknown"]
            assert "process counters" in page.locator("#scope").text_content()
            row = {"type": "assistant", "requestId": "PRIVATE", "message": {
                "id": "PRIVATE", "model": "demo", "usage": {"output_tokens": 80}}}
            with source.open("a") as out:
                print(json.dumps(row), file=out)
            page.locator("td").filter(has_text="80").first.wait_for(timeout=12000)
            assert page.locator(".stat b").first.text_content() == "80"
            assert "readers up" in page.locator("#scope").text_content()
            with page.expect_download() as event:
                page.locator("#download").click()
            scrape = event.value.path().read_text()
            assert 'ai_tokens_total{agent="claude",model="demo",type="output"} 80' in scrape
            assert "PRIVATE" not in scrape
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
            assert page.locator(".chart button").count() == 31
            page.locator(".chart button").last.focus()
            page.keyboard.press("Enter")
            assert page.locator("#from").input_value() == str(day)
            page.locator("#reset").click()
            with page.expect_download() as event:
                page.locator("#download").click()
            snapshot = json.loads(event.value.path().read_text())
            assert snapshot == cli
            # Derive expected totals directly from demo inputs. Thirty Claude
            # events, one Codex increment and one interactive agy response.
            assert snapshot["total"]["events"] == 30 + 1 + 1
            assert snapshot["total"]["tokens"] == 30 * (400 + 600 + 80) + (1000 + 80) + 31
            assert snapshot["total"]["unpriced_tokens"] == 1080 + 31
            assert snapshot["total"]["estimated_nano_usd"] == 30 * (400 * 2500 + 600 * 250 + 80 * 12500)
            assert snapshot["corrected_events"] == 0 and snapshot["oldest_pending_seconds"] is None
        if not live:
            page.get_by_role("button", name="Models", exact=True).click()
            comparison = page.get_by_role("table", name="Models by workload")
            assert "interactive" in comparison.text_content()
            assert "31 of 32 selected events" in page.locator("#content").text_content()
            assert "Version attribution is unavailable" in page.locator("#content").text_content()
            page.locator("#workload").select_option("interactive")
            assert comparison.locator("tbody tr").count() == 1
            assert page.locator(".stat b").first.text_content() == "31"
            assert "1 of 1 selected events" in page.locator("#content").text_content()
            page.locator("#reset").click()
            page.locator("#agent").select_option("agy")
            assert comparison.locator("tbody tr").count() == 1
            assert comparison.locator("td").all_text_contents()[-3:] == ["1", "31", "31"]
            page.locator("#reset").click()
            # Reuse the validated aggregate response with the API's truncation marker.
            truncated = dict(snapshot, detail=[], detail_truncated=True)
            page.route(endpoint, lambda route: route.fulfill(json=truncated), times=1)
            page.locator("#refresh").click()
            page.get_by_text("Detail limit exceeded.", exact=False).wait_for(timeout=3000)
            assert comparison.count() == 0
            assert page.get_by_role("table", name="Models", exact=True).count() == 1
            page.locator("#refresh").click()
            comparison.wait_for(timeout=3000)
            page.get_by_role("button", name="Usage", exact=True).click()
            assert "missing" in page.get_by_role("table", name="Recorded providers").text_content()
            page.locator("#model").select_option("gpt-5")
            assert not page.get_by_role("table", name="Recorded providers").count()
            page.locator("#agent").select_option("claude")
            page.get_by_text("No matching usage").wait_for()
            assert page.locator(".stat b").last.text_content() == "Unknown"
            page.locator("#reset").click()
            page.get_by_role("button", name="Workloads").click()
            assert "Model" in page.locator("th").all_text_contents()
            assert "Unknown" in page.locator("#content").text_content()
            page.locator("#workload").select_option("interactive")
            assert page.locator(".stat b").first.text_content() == "31"
            assert page.locator("tbody tr").count() == 1
            page.locator("#workload").select_option("")
            page.locator("#agent").select_option("claude")
            model = "claude-sonnet-4-6"
            event = {"type": "assistant", "requestId": "new", "timestamp": str(day) + "T00:00:00Z",
                     "message": {"id": "new", "model": model, "usage": {"output_tokens": 42}}}
            (root / "extra").write_text(json.dumps(event) + "\n")
            subprocess.run([binary, "import", "--account", "demo", "--key-file", "demo.key",
                            "--claude", "extra", "--project", "PRIVATE-project", "--task", "PRIVATE-task"], cwd=root, check=True, stdout=subprocess.DEVNULL)
            with page.expect_response("**/api/v1/usage/daily"):
                page.locator("#refresh").click()
            page.get_by_text("32,442", exact=True).wait_for(timeout=3000)
            assert page.locator("#agent").input_value() == "claude"
            assert model in page.locator("#model option").all_text_contents()
            page.locator("#task").select_option("1")
            assert page.locator(".stat b").first.text_content() == "42"
            with page.expect_response("**/api/v1/usage/daily"):
                page.locator("#refresh").click()
            page.get_by_text("32,442", exact=True).wait_for(timeout=3000)
            assert page.locator("#task").input_value() == ""
            page.locator("#project").select_option("1")
            assert page.locator(".stat b").first.text_content() == "42"
            assert "PRIVATE" not in page.locator("#content").text_content()
            page.locator("#model").select_option(model)
            assert page.locator(".stat b").first.text_content() == "42"
        page.locator("#lock").click()
        assert not page.locator("#workspace").is_visible()
        assert not page.locator("#content").text_content()
        assert not page.evaluate("localStorage.length + sessionStorage.length")


def verify_calendar(page, binary, root):
    # March 8 in Chicago was 23 hours long. Both the opening instant and
    # final second count. Neither adjacent second belongs to this report.
    command = ["api", "--token-file", "auth", "--zone", "America/Chicago",
               "--since", "2026-03-08", "--until", "2026-03-09"]
    source = root / "source"
    source.write_text("")
    ingest = [binary, "import", "--claude", "source"]
    subprocess.run(ingest, cwd=root, check=True, stdout=subprocess.DEVNULL)
    with opened(page, binary, root, command):
        page.get_by_text("No recorded usage", exact=True).wait_for()
        assert page.locator(".stat b").all_text_contents() == ["0", "0", "0", "Unknown"]
    observations = [("2026-03-08T05:59:59Z", 100), ("2026-03-08T06:00:00Z", 10),
                    ("2026-03-09T04:59:59Z", 20), ("2026-03-09T05:00:00Z", 200)]
    with source.open("a") as out:
        for stamp, value in observations:
            row = {"type": "assistant", "requestId": stamp, "timestamp": stamp,
                   "message": {"id": stamp, "usage": {"output_tokens": value}}}
            print(json.dumps(row), file=out)
    subprocess.run(ingest, cwd=root, check=True, stdout=subprocess.DEVNULL)
    with opened(page, binary, root, command):
        assert "America/Chicago" in page.locator("#scope").text_content()
        assert page.locator(".chart button").all_text_contents() == [""]
        assert page.locator(".chart button").get_attribute("title") == "2026-03-08 · 30 tokens"
        assert page.locator(".stat b").all_text_contents() == ["30", "2", "30", "Unknown"]
        page.get_by_role("button", name="Workloads").click()
        page.get_by_text("Details unavailable", exact=True).wait_for()
        page.get_by_role("button", name="Models", exact=True).click()
        assert page.get_by_role("table", name="Models by workload").count() == 0
        assert "Enable --workloads" in page.locator("#content").text_content()
        page.get_by_role("button", name="Costs").click()
        page.get_by_text("Payments unavailable", exact=True).wait_for()


def verify_codex_activity(page, binary, root):
    (root / "clients").mkdir()
    source = root / "clients/session.jsonl"
    source.write_text("")
    other = root / "clients/other.jsonl"
    other.write_text("")
    args = ["serve", "--scrape-token-file", "auth", "--codex-root", "clients"]
    with opened(page, binary, root, args):
        page.locator("#scope").filter(has_text="readers up").wait_for(timeout=12000)
        stamp = datetime.datetime.now(datetime.timezone.utc).isoformat()
        rows = [dict(type="session_meta", timestamp=stamp,
                     payload=dict(id="PRIVATE", cli_version="0.177.3", model_provider="openai")),
                dict(type="turn_context", payload=dict(model="gpt-5"))]
        for n in [0, 80]:
            counts = dict(input_tokens=0, cached_input_tokens=0, output_tokens=n,
                          reasoning_output_tokens=0, total_tokens=n)
            rows.append(dict(type="event_msg", timestamp=stamp,
                             payload=dict(type="token_count", info=dict(total_token_usage=counts))))
        complete = dict(type="event_msg", timestamp=stamp, payload=dict(type="task_complete", turn_id="PRIVATE"))
        with source.open("a") as out:
            for row in [*rows, complete, complete]:
                print(json.dumps(row), file=out)
        routes = page.get_by_role("table", name="Recorded provider routes")
        routes.get_by_text("80", exact=True).wait_for(timeout=12000)
        route = routes.locator("tbody tr").filter(has_text="80")
        assert route.locator("td").all_text_contents() == ["codex", "gpt-5", "openai", "output", "80"]
        events = page.get_by_role("table", name="Session activity")
        assert events.locator("td").all_text_contents() == ["codex", "1", "1", "0.177.3"]
        assert "context occupancy" in page.locator("#content").text_content()
        # A second version and an excluded counter must not erase the original observation.
        with other.open("a") as out:
            start = dict(type="session_meta", timestamp=stamp,
                         payload=dict(id="PRIVATE2", cli_version="0.179.0"))
            for row in [start, rows[1], rows[3], rows[2]]:
                print(json.dumps(row), file=out)
        page.locator("#scope").filter(has_text="partial").wait_for(timeout=12000)
        versions = events.locator("td").last.text_content()
        assert set(versions.split(", ")) == {"0.177.3", "0.179.0"}
        assert "Multiple CLI versions" in page.locator("#content").text_content()
        page.get_by_role("button", name="System").click()
        gaps = page.get_by_role("table", name="Collection gaps")
        assert gaps.locator("td").all_text_contents() == ["codex", "0", "1"]
        reasons = page.get_by_role("table", name="Excluded records")
        assert reasons.locator("td").all_text_contents() == ["codex", "counter regression", "1"]
        assert "PRIVATE" not in page.locator("#content").text_content()


def verify_reader_summary(page, binary, root):
    now = datetime.datetime.now(datetime.timezone.utc)
    reset = (now + datetime.timedelta(hours=1)).isoformat()
    usage = {key: dict(status="ok", percent=30, resetsAt=reset)
             for key in ("rolling", "weekly", "monthly")}

    def capture(at, used, deadline):
        usage["rolling"].update(percent=used, resetsAt=deadline)
        subprocess.run([binary, "opencode-quota", "--directory", "go", "--observed-at", at.isoformat()],
                       input=json.dumps({"usage": usage}), text=True, cwd=root, check=True)

    # The rolling deadline has elapsed. Other readings are still inside their TTL.
    capture(now - datetime.timedelta(minutes=2), 95,
            (now - datetime.timedelta(minutes=1)).isoformat())
    args = ["serve", "--scrape-token-file", "auth", "--opencode-quota-dir"]

    def summary():
        return dict(zip(page.locator(".stat span").all_text_contents(),
                        page.locator(".stat b").all_text_contents(), strict=True))

    with opened(page, binary, root, [*args, "go", "--forecast-dir", "trend"]):
        page.locator("#scope").filter(has_text="readers up").wait_for(timeout=12000)
        values = summary()
        assert values.get("Quota feeds up") == "1 / 1", values
        page.get_by_role("button", name="System").click()
        recorder = page.locator("article").filter(has_text="Forecast recorder")
        assert recorder.locator("p").text_content() == "Up"
        page.get_by_role("button", name="Subscriptions").click()
        meters = page.get_by_role("table", name="Subscription meters")
        rolling = meters.locator("tbody tr").filter(has_text="go_rolling")
        weekly = meters.locator("tbody tr").filter(has_text="go_weekly")
        rolling.get_by_text("Stale or unavailable").wait_for(timeout=12000)
        assert weekly.locator("td").nth(4).text_content() == "70%"
        assert summary()["Quota feeds up"] == "1 / 1"
        page.get_by_text("Withheld · stale", exact=False).first.wait_for(timeout=12000)
        capture(now, 7, reset)
        rolling.get_by_text("93%").wait_for(timeout=12000)
        assert weekly.locator("td").nth(4).text_content() == "70%"
        page.get_by_text("go_rolling / five_hour · 2 observed window(s)", exact=False).wait_for(timeout=12000)
        assert not rolling.get_by_text("5%", exact=True).count()
    (root / "source").write_text("")
    with opened(page, binary, root, [*args, "absent", "--claude", "source"]):
        # A failed quota poll can mark coverage partial before the file's
        # first scan. Wait for both independent results in the live view.
        page.locator("#scope").filter(has_text="partial").wait_for(timeout=12000)
        files = page.locator(".stat").filter(has_text="File readers up")
        files.get_by_text("1 / 1", exact=True).wait_for(timeout=12000)
        assert summary()["Quota feeds up"] == "0 / 1"


def verify_quota(page, binary, root):
    command = ["serve", "--codex", "codex.jsonl", "--codex-quota", "--scrape-token-file", "auth"]
    with opened(page, binary, root, command):
        page.get_by_role("button", name="System", exact=True).click()
        page.get_by_role("table", name="Readers").get_by_text("codex", exact=True).wait_for(timeout=12000)
        page.get_by_role("button", name="Subscriptions").click()
        page.get_by_text("35%", exact=True).wait_for(timeout=12000)
        meter = page.locator("tbody tr").first.locator("td").all_text_contents()
        assert meter[:5] == ["local", "codex", "primary", "weekly", "35%"]
        assert all(v != "Unknown" for v in meter[5:])
        page.get_by_text("Forecasts are unavailable in this build or profile.", exact=True).wait_for()


def check_report(data, expected):
    # Same evidence as the browser, checked independently of its formatting.
    result = subprocess.run([sys.executable, "-IB", Path(__file__).with_name("check-reports.py")],
                            input=json.dumps(data), text=True, capture_output=True)
    assert result.returncode == expected, (result.returncode, expected)
    assert "PRIVATE" not in result.stdout + result.stderr


def verify_statements(page, binary, root):
    def private(name, text):
        path = root / name
        path.touch(mode=0o600)
        path.write_text(text)

    private("bill", """version=1
account="demo"
scope="local"
currency="USD"
zone="UTC"
since="2026-03-01"
until="2026-04-01"
entries=[{id="fee",kind="subscription",nano_usd=20000000000},{id="usage",kind="charge",nano_usd=0},
         {id="credit",kind="credit",nano_usd=0},{id="settled",kind="payment",nano_usd=20000000000}]
""")
    private("rates", """version=1
currency="USD"
[[rates]]
agent="codex"
model="gpt-5"
from=0
until=4102444800
nano_usd={input_inclusive=1,output_inclusive=2}
""")
    scope = ["--account", "demo"]
    command = ["api", "--token-file", "auth", *scope, "--since", "2026-03-01", "--until", "2026-04-01",
               "--statement", "bill", "--budget-nano-usd", "19000000000", "--prices", "rates"]
    source = root / "codex"
    source.write_text("")
    ingest = [binary, "import", *scope, "--codex", "codex"]
    subprocess.run(ingest, cwd=root, check=True, stdout=subprocess.DEVNULL)
    report = [binary, "report", "--daily", *command[3:]]
    evidence = json.loads(subprocess.check_output(report, cwd=root))
    check_report(evidence, 0)
    evidence["financial"]["net_nano_usd"] += 1
    check_report(evidence, 1)
    with opened(page, binary, root, command):
        page.get_by_role("button", name="Costs").click()
        estimate = page.locator(".stat b").last
        assert estimate.text_content() == "$0.00"
        assert "$-20.00" in page.locator("#content").text_content()
        assert "Statement budget exceeded" in page.locator("#content").text_content()
        page.locator("#through").fill("2026-03-08")
        page.locator("#through").dispatch_event("change")
        assert estimate.text_content() == "Unknown"
        assert "Comparison hidden" in page.locator("#content").text_content()
        assert "Statement budget exceeded" not in page.locator("#content").text_content()
        assert "$-20.00" not in page.locator("#content").text_content()
        page.locator("#reset").click()
        assert estimate.text_content() == "$0.00"

    def sample(stamp, n):
        return dict(type="event_msg", timestamp=stamp, payload=dict(type="token_count",
                    info=dict(total_token_usage=dict(input_tokens=n, output_tokens=n))))

    rows = [dict(type="session_meta", payload=dict(id="PRIVATE")),
            dict(type="turn_context", payload=dict(model="gpt-5")),
            sample("2026-02-28T23:59:00Z", 0), sample("2026-03-01T00:01:00Z", 10)]
    with source.open("a") as out:
        for row in rows:
            print(json.dumps(row), file=out)
    subprocess.run(ingest, cwd=root, check=True, stdout=subprocess.DEVNULL)
    check_report(json.loads(subprocess.check_output(report, cwd=root)), 2)
    check_report(json.loads(subprocess.check_output(report[:-2], cwd=root)), 2)
    with opened(page, binary, root, command):
        page.get_by_role("button", name="Costs").click()
        # The whole 10 * (1 + 2) nanodollar increment could belong to either month.
        assert "$-20.00 to $-19.99999997" in page.locator("#content").text_content()
        assert page.get_by_role("table", name="Recorded cash flows").locator("tbody tr").count() == 5
    with opened(page, binary, root, command[:-2]):
        page.get_by_role("button", name="Costs").click()
        content = page.locator("#content").text_content()
        assert "Comparison withheld" in content and "effective prices" in content
        assert "Statement budget exceeded" in content
        assert "API estimate minus net" not in content

    # A change in effective rates inside March can invalidate a comparison
    # even when neither endpoint crosses the statement boundary.
    rows[2:] = [sample("2026-03-02T00:00:00Z", 0), sample("2026-03-20T00:00:00Z", 10)]
    internal = root / "internal"
    internal.mkdir(mode=0o700)
    (internal / "codex").write_text("".join(json.dumps(row) + "\n" for row in rows))
    private("internal/bill", (root / "bill").read_text())
    # Coverage starts on March 10, between the two readings.
    private("internal/rates", (root / "rates").read_text().replace("from=0", "from=1773100800"))
    subprocess.run(ingest, cwd=internal, check=True, stdout=subprocess.DEVNULL)
    with opened(page, binary, internal, command):
        page.get_by_role("button", name="Costs").click()
        content = page.locator("#content").text_content()
        assert "Comparison withheld" in content
        assert "consistent price throughout the usage interval" in content
        assert "crossing" not in content.lower()


def verify_sessions(page, binary, root):
    directory = root / "sessions"
    for version, elapsed, api in [("2.1.90", 1000, 200), ("2.1.90", 41000, 2200),
                                  ("2.1.346", 50000, 3000), ("2.1.346", 80000, 4000)]:
        row = dict(session_id="PRIVATE", version=version, model=dict(id="demo"),
                   cost=dict(total_duration_ms=elapsed, total_api_duration_ms=api),
                   context_window=dict(context_window_size=100000, total_input_tokens=65000))
        subprocess.run([binary, "claude-session", "--directory", directory, "--workload", "coding"],
                       input=json.dumps(row).encode(), check=True)
    cli = json.loads(subprocess.check_output([binary, "sessions", "--directory", directory]))
    with opened(page, binary, root, ["serve", "--claude-session-dir", "sessions",
                                     "--scrape-token-file", "auth"]):
        endpoint = page.url + "api/v1/sessions"
        assert page.request.get(endpoint).status == 401
        headers = {"Authorization": "Bearer " + (root / "auth").read_text()}
        assert page.request.get(endpoint + "?path=PRIVATE", headers=headers).status == 400
        report = page.request.get(endpoint, headers=headers).json()
        assert report["comparisons"] == cli["comparisons"] and "PRIVATE" not in json.dumps(report)
        page.get_by_role("button", name="Sessions", exact=True).click()
        rows = page.get_by_role("table", name="Workloads by CLI version").locator("tbody tr")
        rows.first.wait_for(timeout=5000)
        assert rows.count() == 2
        assert rows.first.locator("td").all_text_contents() == [
            "coding", "demo", "2.1.90", "1", "40,000", "1", "2,000", "1", "65,000 / 100,000"]
        assert rows.last.locator("td").all_text_contents()[2:7] == ["2.1.346", "1", "30,000", "1", "1,000"]
        assert "Excluded intervals · 1" in page.locator("#content").text_content()
        assert "PRIVATE" not in page.locator("#content").text_content()


def verify_forecasts(page, binary, root):
    trend = root / "trend"
    trend.mkdir(mode=0o700)
    history = trend / "observations.jsonl"
    history.touch(mode=0o600)
    (root / "empty").write_text("")
    now = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    # Three scoreable periods on the same UTC weekday. The third
    # weekday prediction has support from the first two. A refill in
    # another period must contribute neither a score nor support.
    rows = []
    for i in range(5):
        start = now - 3600 - (4 - i) * 604800
        levels = [(0, .2), (1800, .15), (3600, .1)]
        if i < 4:
            levels.append((7260, 0))
        if i == 1:
            levels.append((10799, .8))
        for delta, left in levels:
            rows.append(dict(agent="codex", bucket="primary", window="weekly",
                             at=start + delta, reset=start + 10800, remaining=left))
    command = ["serve", "--codex", "empty", "--codex-quota", "--forecast-dir", "trend",
               "--scrape-token-file", "auth"]
    for withheld in (True, False):
        observations = rows[:-1] if withheld else rows
        history.write_text("".join(json.dumps(row) + "\n" for row in observations))
        evidence = json.loads(subprocess.check_output([binary, "forecast", "--directory", history.parent]))
        check_report(evidence, 0)
        evidence["meters"][0]["backtest"]["recent"]["windows"] += 1
        check_report(evidence, 1)
        with opened(page, binary, root, command):
            page.get_by_role("button", name="Subscriptions").click()
            score = page.get_by_role("table", name="Forecast history", exact=False)
            score.wait_for(timeout=12000)
            assert "Support windows" in score.locator("th").all_text_contents()
            calibration = page.get_by_role("table", name="Warning calibration", exact=False)
            first = calibration.locator("tbody tr").first.locator("td").all_text_contents()
            assert first[:5] == ["Recent", "Warned", "3", "3", "100%"] and first[-1] == "80%"
            errors = page.get_by_role("table", name="Probability errors", exact=False)
            assert errors.locator("tbody tr").first.locator("td").all_text_contents() == ["Recent", "2", "0.087", "0"]
            values = score.locator("tbody tr")
            assert values.first.locator("td").all_text_contents() == ["Recent", "3", "1", "0", "0", "0", "3", "60 s"]
            assert values.last.locator("td").all_text_contents() == ["Same weekday", "3", "2", "2", "0", "0", "1", "60 s"]
            content = page.locator("#content").text_content()
            assert "balance increased · 1" in content
            assert ("Withheld · stale" if withheld else "Above sustainable pace") in content
            if not withheld:
                # Feed and forecast refresh independently. A new reset observed
                # by the feed cannot be paired with the previous projection.
                newer = dict(agent="codex", bucket="primary", scope="local", window="weekly",
                             observed_at=now, available=True, ratio=.95)

                def refresh(route):
                    current = route.fetch().json()
                    route.fulfill(json=dict(current, meters=[newer]))

                for reason, deadline in [("windows", now + 604800), ("balances", now + 7200)]:
                    newer["reset"] = deadline
                    page.route("**/api/v1/usage/live", refresh, times=1)
                    page.locator("#refresh").click()
                    page.get_by_text("95%", exact=True).wait_for(timeout=3000)
                    page.get_by_text(f"Withheld · live and recorded {reason} differ").wait_for(timeout=3000)
                    assert "Above sustainable pace" not in page.locator("#content").text_content()
                    assert score.is_visible()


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
        verify_quota(tab, executable, work)
        readers = Path(tmp) / "readers"
        readers.mkdir(mode=0o700)
        verify_reader_summary(tab, executable, readers)
        verify_codex_activity(tab, executable, readers)
        calendar = Path(tmp) / "calendar"
        calendar.mkdir(mode=0o700)
        verify_calendar(tab, executable, calendar)
        checks = Path(tmp) / "comparison"
        checks.mkdir(mode=0o700)
        verify_statements(tab, executable, checks)
        verify_sessions(tab, executable, checks)
        verify_forecasts(tab, executable, checks)
        browser.close()
        assert not errors, errors
        print("Dashboard matched demo totals, workload filters, live activity, 35% quota, DST, forecast exclusions and statement comparisons.")
