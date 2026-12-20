"""Disposable loopback test. Requires the release binary and four local tools."""
import argparse
import datetime
import json
import os
import secrets
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOCAL = "127.0.0.1"
CLIENT = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def read(url, payload=None, token=None):
    req = urllib.request.Request(url)
    if token:
        req.add_unredirected_header("Authorization", "Bearer " + token)
    if payload:
        req.add_header("Content-Type", "application/json")
        req.data = json.dumps(payload).encode()
    with CLIENT.open(req, timeout=3) as response:
        return response.read().decode()


def wait(check, label):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        try:
            if result := check():
                return result
        except (OSError, urllib.error.URLError, ValueError, KeyError, IndexError):
            pass
        time.sleep(0.2)
    raise RuntimeError("Timed out waiting for " + label)


def ports(count):
    sockets = [socket.socket() for _ in range(count)]
    for sock in sockets:
        sock.bind((LOCAL, 0))
    result = [sock.getsockname()[1] for sock in sockets]
    for sock in sockets:
        sock.close()
    return result


def run(work, processes, args):
    scrape, prom, graf, alloy, http, grpc, ingest, rh, rg, relay_h, relay_g = ports(11)
    backend = f"http://{LOCAL}:{prom}"
    ui = f"http://{LOCAL}:{graf}"
    metrics = f"http://{LOCAL}:{scrape}/metrics"

    scrape_token = secrets.token_hex(32)
    auth_path = work / "scrape-token"
    auth_path.touch(mode=0o600)
    auth_path.write_text(scrape_token)

    def start(name, *command, **env):
        with (work / name).open("w") as log:
            processes.append(subprocess.Popen(
                command, cwd=work, stdout=log, stderr=subprocess.STDOUT,
                env=dict(PATH=os.environ["PATH"], HOME=str(work), **env),
            ))

    for folder in ("dashboards", "provisioning/dashboards", "provisioning/datasources"):
        (work / folder).mkdir(parents=True)
    shutil.copy(HERE / "dashboard.json", work / "dashboards")
    (work / "provisioning/datasources/demo.yaml").write_text(f"""apiVersion: 1
datasources:
  - name: Local usage
    type: prometheus
    uid: agent-prom
    access: proxy
    url: {backend}
    isDefault: true
    jsonData:
      timeInterval: 1s
""")
    (work / "provisioning/dashboards/demo.yaml").write_text(f"""apiVersion: 1
providers:
  - name: usage
    type: file
    options:
      path: {work}/dashboards
""")
    (work / "config.alloy").write_text(f"""
prometheus.scrape "usage" {{
  targets = [{{"__address__" = "{LOCAL}:{scrape}"}}]
  scrape_interval = "1s"
  scrape_timeout = "900ms"
  bearer_token_file = "{auth_path}"
  forward_to = [prometheus.remote_write.usage.receiver]
}}
prometheus.remote_write "usage" {{
  endpoint {{
    url = "{backend}/api/v1/write"
    queue_config {{
      batch_send_deadline = "500ms"
    }}
  }}
}}
""")
    shutil.copy(HERE / "alerts.yml", work / "alerts.yml")
    (work / "prom.yml").write_text("scrape_configs: []\nrule_files: [alerts.yml]\n")
    (work / "collector.yml").write_text(f"""receivers:
  otlp/http:
    protocols:
      http:
        endpoint: {LOCAL}:{http}
  otlp/grpc:
    protocols:
      grpc:
        endpoint: {LOCAL}:{grpc}
exporters:
  file/http:
    path: {work}/http.jsonl
  file/grpc:
    path: {work}/grpc.jsonl
service:
  telemetry:
    metrics:
      level: none
  pipelines:
    metrics/http:
      receivers: [otlp/http]
      exporters: [file/http]
    metrics/grpc:
      receivers: [otlp/grpc]
      exporters: [file/grpc]
""")
    alloy_env = {}
    receiver = ""
    if args.alloy:
        with (work / "config.alloy").open("a") as out:
            out.write(f"""
otelcol.receiver.otlp "out_http" {{
  http {{ endpoint = "{LOCAL}:{relay_h}" }}
  output {{ metrics = [otelcol.exporter.otlphttp.to_http.input] }}
}}
otelcol.receiver.otlp "out_grpc" {{
  grpc {{ endpoint = "{LOCAL}:{relay_g}" }}
  output {{ metrics = [otelcol.exporter.otlp.to_grpc.input] }}
}}
otelcol.exporter.otlphttp "to_http" {{
  client {{ endpoint = "http://{LOCAL}:{http}" }}
}}
otelcol.exporter.otlp "to_grpc" {{
  client {{
    endpoint = "{LOCAL}:{grpc}"
    tls {{ insecure = true }}
  }}
}}
""")
        http, grpc = relay_h, relay_g
    if args.native:
        # Feed the same intervals down both transports to test replay suppression.
        token = secrets.token_hex(32)
        auth = work / "auth"
        auth.touch(mode=0o600)
        auth.write_text(token)
        mapping = "claude-activity" if args.session_check else args.native
        receiver = f'native_mapping = "{mapping}"\nreceive_http = {rh}\nreceive_grpc = {rg}\nreceiver_token_file = "auth"\n'
        (work / "sender.yml").write_text(f"""receivers:
  otlp:
    protocols:
      http:
        endpoint: {LOCAL}:{ingest}
exporters:
  otlp_http:
    endpoint: http://{LOCAL}:{rh}
    compression: none
    headers:
      authorization: "Bearer ${{env:DEMO_TOKEN}}"
  otlp_grpc:
    endpoint: {LOCAL}:{rg}
    compression: none
    tls:
      insecure: true
    headers:
      authorization: "Bearer ${{env:DEMO_TOKEN}}"
service:
  telemetry:
    metrics:
      level: none
  pipelines:
    metrics:
      receivers: [otlp]
      exporters: [otlp_http, otlp_grpc]
""")
        if args.alloy:
            alloy_env["DEMO_TOKEN"] = token
            with (work / "config.alloy").open("a") as out:
                out.write(f"""
otelcol.receiver.otlp "native" {{
  http {{ endpoint = "{LOCAL}:{ingest}" }}
  output {{ metrics = [otelcol.exporter.otlphttp.input_http.input, otelcol.exporter.otlp.input_grpc.input] }}
}}
otelcol.exporter.otlphttp "input_http" {{
  client {{
    endpoint = "http://{LOCAL}:{rh}"
    compression = "none"
    headers = {{"Authorization" = "Bearer " + sys.env("DEMO_TOKEN")}}
  }}
}}
otelcol.exporter.otlp "input_grpc" {{
  client {{
    endpoint = "{LOCAL}:{rg}"
    compression = "none"
    headers = {{"Authorization" = "Bearer " + sys.env("DEMO_TOKEN")}}
    tls {{ insecure = true }}
  }}
}}
""")
        else:
            start("sender.log", "otelcol", "--config=sender.yml", DEMO_TOKEN=token)

    codex_native = args.native == "codex"
    gemini_native = args.native == "gemini"

    def native(live):
        points = []
        end = str(time.time_ns())
        for kind, delta in [("output", 80), ("input", 400), ("cacheRead", 600), ("cacheCreation", 25)]:
            attrs = [dict(key=k, value=dict(stringValue=v)) for k, v in
                     [("session.id", "synthetic"), ("type", kind), ("model", "demo")]]
            points.append(dict(attributes=attrs, asInt=str(120 + (delta if live else 0)),
                               startTimeUnixNano=str(origin), timeUnixNano=end))
        metric = dict(name="claude_code.token.usage", unit="tokens",
                      sum=dict(isMonotonic=True, aggregationTemporality=2, dataPoints=points))
        if gemini_native:
            points.clear()
            for kind, delta in [("input", 1000), ("cache", 600), ("output", 50), ("thought", 30), ("tool", 7)]:
                attrs = [dict(key=k, value=dict(stringValue=v)) for k, v in
                         [("session.id", "synthetic"), ("installation.id", "synthetic"),
                          ("model", "gemini-2.5-pro"), ("type", kind)]]
                points.append(dict(attributes=attrs, asInt=str(120 + (delta if live else 0)),
                                   startTimeUnixNano=str(origin), timeUnixNano=end))
            metric = dict(name="gemini_cli.token.usage",
                          sum=dict(isMonotonic=True, aggregationTemporality=2, dataPoints=points))
        if codex_native:
            points = []
            for kind, delta in [("input", 1000), ("output", 80), ("total", 1080),
                                ("cached_input", 600), ("reasoning_output", 30), ("cache_write_input", 0)]:
                attrs = [dict(key=k, value=dict(stringValue=v)) for k, v in
                         [("model", "gpt-5"), ("token_type", kind)]]
                point = dict(attributes=attrs, startTimeUnixNano=str(origin), timeUnixNano=end)
                if kind == "output":
                    # First observation after an explicitly empty histogram.
                    point.update(count="1" if live else "0", sum=delta if live else 0,
                                 explicitBounds=[60], bucketCounts=["0", "1" if live else "0"])
                else:
                    point.update(count="3" if live else "1", sum=120 + (delta if live else 0))
                points.append(point)
            metric = dict(name="codex.turn.token_usage",
                          histogram=dict(aggregationTemporality=2, dataPoints=points))
        batch = dict(resourceMetrics=[dict(scopeMetrics=[dict(metrics=[metric])])])
        wait(lambda: read(f"http://{LOCAL}:{ingest}/v1/metrics", batch), "sender")
        target = len(points) * (4 if live else 2)
        wait(lambda: f'ai_exporter_metrics_received_total{{source="otlp"}} {target}' in read(metrics, token=scrape_token).splitlines(),
             "matched native input on both transports")

    start("prom.log", "prometheus", "--config.file=prom.yml",
          f"--web.listen-address={LOCAL}:{prom}", "--web.enable-remote-write-receiver")
    start("collector.log", "otelcol", "--config=collector.yml")
    start("alloy.log", "alloy", "run", "--disable-reporting",
          f"--server.http.listen-addr={LOCAL}:{alloy}", "config.alloy", **alloy_env)
    start("grafana.log", "grafana", "server", "--homepath", str(args.grafana_home.resolve()),
          GF_SERVER_HTTP_ADDR=LOCAL, GF_SERVER_HTTP_PORT=str(graf),
          GF_PATHS_DATA=str(work / "data-gf"), GF_PATHS_LOGS=str(work / "logs"),
          GF_PATHS_PLUGINS=str(work / "plugins"), GF_PATHS_PROVISIONING=str(work / "provisioning"),
          GF_ANALYTICS_REPORTING_ENABLED="false", GF_ANALYTICS_CHECK_FOR_UPDATES="false",
          GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES="false", GF_PLUGINS_PREINSTALL_DISABLED="true",
          GF_AUTH_ANONYMOUS_ENABLED="true", GF_AUTH_ANONYMOUS_ORG_ROLE="Viewer",
          GF_SECURITY_ADMIN_PASSWORD=secrets.token_hex(32))
    sources = [work / agent for agent in ("claude", "codex", "agy")]

    codex_source = 'codex = "codex"'
    if codex_native:
        sessions = work / "sessions"
        sessions.mkdir()
        sources[1] = sessions / "a.jsonl"
        delayed = sessions / "b.jsonl"
        delayed.touch()
        codex_source = '[watch]\ncodex_root = "sessions"'

    def append(rows):
        for path, row in zip(sources, rows, strict=True):
            with path.open("a") as out:
                print(json.dumps(row), file=out)

    def codex(**counts):
        return dict(type="event_msg", payload=dict(type="token_count", info=dict(
            total_token_usage=counts)))

    def fixture(idx, output):
        return [
            dict(type="assistant", requestId=f"r{idx}",
                 timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(), message=dict(
                id=f"m{idx}", model="demo", usage=dict(output_tokens=80, input_tokens=400,
                cache_read_input_tokens=600, cache_creation_input_tokens=25))),
            codex(input_tokens=1500 if idx else 500, cached_input_tokens=700 if idx else 100,
                  output_tokens=output, reasoning_output_tokens=40 if idx else 10,
                  total_tokens=(1500 if idx else 500) + output),
            dict(event="result", result=dict(conversation_id=str(idx), status="SUCCESS",
                 usage=dict(input_tokens=1000, output_tokens=31, total_tokens=1031,
                            cache_read_tokens=600, thinking_tokens=10))) if args.headless else
            dict(type="PLANNER_RESPONSE", step_index=idx, status="DONE", source="MODEL",
                 model="gemini-4-neon-high", input_tokens=100, cache_read_tokens=400, output_tokens=31),
        ]

    append(fixture(0, 120))
    sources[1].write_text("")
    config = work / "exporter.toml"
    config.touch(mode=0o600)
    prices = work / "prices.toml"
    prices.touch(mode=0o600)
    prices.write_text((HERE / "prices.toml").read_text())
    agy_source = 'agy_headless = "agy"' if args.headless else 'agy = "agy"\nconversation = "demo"'
    if args.session_check:
        receiver += 'claude_session_dir = "context"\n'
        for name, used, limit in [("one", 65000, 100000), ("two", 80000, 200000)]:
            observation = dict(session_id=name, version="2.1.346", model=dict(id="demo"),
                               cost=dict(total_duration_ms=42000, total_api_duration_ms=800),
                               context_window=dict(context_window_size=limit, total_input_tokens=used))
            subprocess.run([args.binary.resolve(), "claude-session", "--workload", "review",
                            "--directory", work / "context"], input=json.dumps(observation).encode(), check=True)
    forecast_settings = 'forecast_dir = "trend"' if args.forecast else ""
    config.write_text(f"""version = 1
{forecast_settings}
state_dir = "state"
prices = "prices.toml"
codex_quota = true
claude_quota_dir = "quota"
agy_quota_dir = "agy-quota"
port = {scrape}
scrape_token_file = "scrape-token"
otlp_http = {http}
otlp_grpc = {grpc}
poll_ms = 100
export_ms = 500
{receiver}
[sources]
claude = ["claude"]
{agy_source}
{codex_source}
""")
    if args.opencode:
        import opencode_fixture as oc_fixture
        db = sqlite3.connect(work / "PRIVATE.db")
        db.executescript(oc_fixture.SCHEMA)
        config.write_text(f"""opencode_db = "PRIVATE.db"
dashboard = {str(args.check_activity).lower()}
port = {scrape}
prices = "prices.toml"
scrape_token_file = "scrape-token"
otlp_http = {http}
otlp_grpc = {grpc}
poll_ms = 100
export_ms = 500
opencode_quota_dir = "go"
[sources]
codex = "codex"
""")
        with prices.open("a") as out:
            out.write("""
[[rates]]
agent = "opencode"
provider = "openai"
model = "gpt-5"
from = 0
until = 4102444800
nano_usd = { input = 2500, cache_read = 500, cache_write = 0, output = 20000, reasoning = 10000 }
""")
    if gemini_native:
        config.write_text(f"""version = 1
port = {scrape}
scrape_token_file = "scrape-token"
otlp_http = {http}
otlp_grpc = {grpc}
export_ms = 500
{receiver}
""")
    initial = (args.upgrade_from or args.binary).resolve()
    start("exporter.log", str(initial), "serve", "--config", "exporter.toml")
    wait(lambda: sum(line.startswith("ai_collector_up{") and line.endswith(" 1")
                     for line in read(metrics, token=scrape_token).splitlines()) == (0 if gemini_native else 2 if args.opencode else 3), "sources")
    origin = time.time_ns()
    if args.native:
        native(False)
    if args.codex_spawn:
        # The copied parent has a different route, model and cumulative
        # count. Only the child's first complete response earns 80 tokens.
        stamp = datetime.datetime.now(datetime.timezone.utc).isoformat()
        source = dict(subagent=dict(thread_spawn=dict(parent_thread_id="parent")))
        own = dict(input_tokens=0, cached_input_tokens=0, cache_write_input_tokens=0,
                   output_tokens=80, reasoning_output_tokens=0, total_tokens=80)
        with sources[1].open("a") as out:
            for n, (kind, payload) in enumerate([
                ("session_meta", dict(id="child", session_id="parent", parent_thread_id="parent",
                                      history_mode="paginated", model_provider="openai",
                                      forked_from_id="parent", source=source, cli_version="0.179.0",
                                      subagent_history_start_ordinal=4)),
                ("session_meta", dict(id="parent", session_id="parent", history_mode="paginated",
                                      model_provider="openrouter")),
                ("turn_context", dict(model="PRIVATE-parent")),
                ("event_msg", fixture(0, 120)[1]["payload"]),
                ("turn_context", dict(model="gpt-5")),
                ("event_msg", dict(type="token_count", info=dict(total_token_usage=own, last_token_usage=own))),
                ("event_msg", dict(type="task_complete", turn_id="child-turn")),
            ]):
                print(json.dumps(dict(type=kind, timestamp=stamp, ordinal=n, payload=payload)), file=out)
    else:
        with sources[1].open("a") as out:
            print(json.dumps(dict(type="session_meta", timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                                  payload=dict(id="demo", cli_version="0.177.3",
                                               model_provider="openai" if args.opencode else None))), file=out)
            print(json.dumps(dict(type="turn_context", payload=dict(model="gpt-5"))), file=out)
            print(json.dumps(fixture(0, 120)[1]), file=out)
            if args.check_activity:
                completed = dict(type="event_msg", timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                                 payload=dict(type="task_complete", turn_id="demo"))
                for _ in range(2):
                    print(json.dumps(completed), file=out)
    # Warm up a previously absent Codex series, then measure the next 80.
    if args.opencode and not args.codex_spawn:
        append(fixture(0, 200))
    elif not args.opencode and not codex_native:
        append(fixture(0, 121))
    dashboard = wait(lambda: json.loads(read(ui + "/api/dashboards/uid/agent-live"))["dashboard"],
                     "provisioned dashboard")
    queries = {p["id"]: p["targets"][0]["expr"] for p in dashboard["panels"]}

    def frames(query):
        response = read(ui + "/api/ds/query", dict(
            queries=[dict(refId="A", datasource=dict(type="prometheus", uid="agent-prom"),
                          expr=query, instant=True, range=False, intervalMs=1000)],
            **{"from": "now-5m", "to": "now"}))
        return json.loads(response)["results"]["A"]["frames"]

    def cache_ratio():
        return [f["data"]["values"][-1][-1] for f in frames(queries[14])
                if f["data"]["values"] and f["data"]["values"][-1]]

    def check(panel_id, family, expected, dimensions=("agent", "model", "type"), gauge=False):
        prom_name = family if gauge else family + "_total"
        query = queries[panel_id] if panel_id else prom_name

        def raw():
            lines = read(metrics, token=scrape_token).splitlines()
            if not dimensions:
                return [line for line in lines if line.startswith(prom_name + " ")] == [
                    f"{prom_name} {expected[()]}"]
            actual = {line for line in lines if line.startswith(prom_name + "{")}
            samples = set()
            for key, n in expected.items():
                tags = ",".join(f'{k}="{v}"' for k, v in zip(dimensions, key, strict=True)
                                if v is not None)
                samples.add(f"{prom_name}{{{tags}}} {n}")
            return actual == samples

        def labels(item):
            return tuple(item.get(k) for k in dimensions)

        def stored():
            result = json.loads(read(backend + "/api/v1/query?" + urllib.parse.urlencode(
                {"query": query})))["data"]["result"]
            return {labels(r["metric"]): float(r["value"][1]) for r in result} == expected

        def panel():
            return {labels(f["schema"]["fields"][-1]["labels"]):
                    f["data"]["values"][-1][-1] for f in frames(query)
                    if f["data"]["values"] and f["data"]["values"][-1]} == expected

        def collector(transport):
            lines = (work / (transport + ".jsonl")).read_text().splitlines()
            batch = json.loads(lines[-1])
            return {labels({a["key"]: a["value"]["stringValue"] for a in p.get("attributes", [])}):
                    float(p.get("asInt", p.get("asDouble", 0)))
                    for r in batch["resourceMetrics"] for s in r["scopeMetrics"]
                    for m in s["metrics"] if m["name"] == family
                    for p in m["gauge" if gauge else "sum"]["dataPoints"]} == expected

        for name, fn in [("raw", raw), ("Prometheus", stored), ("Grafana", panel),
                         ("HTTP", lambda: collector("http")), ("gRPC", lambda: collector("grpc"))]:
            wait(fn, family + " at " + name)
            print(family, name, "matched", round(time.monotonic() - start_time, 2), "s", flush=True)

    if gemini_native:
        start_time = time.monotonic()
        key = ("gemini", "gemini-2.5-pro")
        expected = {"input_inclusive": 1000, "output": 50, "reasoning": 30, "tool_input": 7}
        check(1, "ai_tokens", {(*key, k): 0 for k in expected})
        native(True)
        check(1, "ai_tokens", {(*key, k): n for k, n in expected.items()})
        check(11, "ai_included_tokens", {(*key, "cache_read"): 600})
        print("Verified Gemini +1087 once across two transports. Cache 600 is included in input.")
        return

    if args.opencode:
        # The routes come from the recorded model, independent of the model ID.
        start_time = time.monotonic()
        observed = int(time.time())
        deadlines = {"rolling": observed + 3600, "weekly": observed + 15, "monthly": observed + 864000}
        dims = ("agent", "bucket", "scope", "window")
        rolling = ("opencode", "go_rolling", "local", "five_hour")
        weekly = ("opencode", "go_weekly", "local", "weekly")
        monthly = ("opencode", "go_monthly", "local", "monthly")

        def capture_go(when, used):
            def stamp(at):
                return datetime.datetime.fromtimestamp(at, datetime.timezone.utc).isoformat()
            payload = {"usage": {key: dict(status="rate-limited" if pct == 100 else "ok",
                                           percent=pct, resetsAt=stamp(deadlines[key]))
                                 for key, pct in zip(("rolling", "weekly", "monthly"), used, strict=True)},
                       "account": "PRIVATE"}
            subprocess.run([initial, "opencode-quota", "--directory", work / "go",
                            "--observed-at", stamp(when)], input=json.dumps(payload).encode(), check=True)

        capture_go(observed, (30, 100, 50))
        check(8, "ai_quota_remaining_ratio", {rolling: 0.7, weekly: 0, monthly: 0.5}, dims, gauge=True)
        check(None, "ai_quota_reset_timestamp_seconds",
              {rolling: observed + 3600, weekly: observed + 15, monthly: observed + 864000}, dims, gauge=True)
        check(None, "ai_quota_window_duration_seconds", {rolling: 18000, weekly: 604800}, dims, gauge=True)
        check(None, "ai_quota_last_observation_timestamp_seconds",
              dict.fromkeys([rolling, weekly, monthly], observed), dims, gauge=True)
        # Wait for only the weekly meter to expire. Then observe a new period.
        check(15, "ai_quota_available", {rolling: 1, weekly: 0, monthly: 1}, dims, gauge=True)
        renewed = int(time.time())
        deadlines["weekly"] = renewed + 604800
        capture_go(renewed, (30, 0, 50))
        check(8, "ai_quota_remaining_ratio", {rolling: 0.7, weekly: 1, monthly: 0.5}, dims, gauge=True)
        check(None, "ai_quota_reset_timestamp_seconds",
              {rolling: observed + 3600, weekly: renewed + 604800, monthly: observed + 864000}, dims, gauge=True)
        counts = dict(input=400, output=50, reasoning=30, cache_read=600, cache_write=0)
        now = time.time_ns() // 1_000_000
        for mid, sid, created, route in [("copy", "child", 1999, "openai"),
                                          ("direct", "child", now, "openai"),
                                          ("routed", "other", now, "openrouter")]:
            data = oc_fixture.message(created, now - int(args.stale_step and mid == "direct"), route)
            oc_fixture.insert(db, mid, sid, data)
        db.commit()
        # The direct step still has its previous completion. Only the
        # equal-time step is settled. Correct the stale row in place.
        expected = {("opencode", "gpt-5", kind): count for kind, count in counts.items()}
        expected.update({("codex", "gpt-5", kind): 80 if kind == "output" else 0
                         for kind in ["input", "cache_read", "output", "reasoning"]})
        if args.stale_step:
            check(1, "ai_tokens", expected)
            db.execute("UPDATE session_message SET data=json_set(data,'$.time.completed',?) WHERE id='direct'",
                       (now + 1,))
            db.commit()
        routes = {("opencode", "gpt-5", provider, kind): count
                  for provider in ["openai", "openrouter"] for kind, count in counts.items()}
        for kind, count in counts.items():
            expected[("opencode", "gpt-5", kind)] += count
        routes.update({("codex", "gpt-5", "openai", kind): n
                       for (agent, _, kind), n in expected.items() if agent == "codex"})
        check(1, "ai_tokens", expected)
        check(33, "ai_provider_tokens", routes, ("agent", "model", "provider", "type"))
        check(12, "ai_estimated_cost_usd", {("opencode", "gpt-5", k): v for k, v in
               dict(input=0.001, cache_read=0.0003, cache_write=0, output=0.001, reasoning=0.0003).items()})
        check(13, "ai_unpriced_tokens", {("opencode", "gpt-5", None): 1080, ("codex", "gpt-5", None): 80})
        assert sum(expected.values()) == 2240 and sum(routes.values()) == 2240
        assert sum(n for k, n in routes.items() if k[2] == "openai") == 1160
        if args.check_activity:
            raw = read(f"http://{LOCAL}:{scrape}/api/v1/activity", token=scrape_token)
            assert "PRIVATE" not in raw and scrape_token not in raw
            view = json.loads(raw)
            assert view["classified_tokens"] == 2240
            assert {(r["agent"], r["model"], r["provider"], r["kind"]): r["value"]
                    for r in view["provider_tokens"]} == routes
            assert view["readers"]["opencode"]["quota_up"] is True
            assert ("0.179.0" if args.codex_spawn else "0.177.3") in view["readers"]["codex"]["versions"]
            assert view["readers"]["codex"]["sessions_started"] == (0 if args.codex_spawn else 1)
            assert view["readers"]["codex"]["turns_completed"] == 1
            print("Authenticated dashboard matched the provider breakdown with 2240 classified.", flush=True)
        # Import the same active WAL twice, then force fresh observations at
        # every sink. A new step would expose any history added to live usage.
        def history(*command):
            return json.loads(subprocess.check_output([initial, *command], cwd=work))
        if args.shared_history:
            from shared_history import replay
            replay(work, history)
        for accepted in (3, 0):
            summary = history("import", "--opencode-db", "PRIVATE.db", "--codex", "codex")
            assert summary["accepted"] == accepted
            assert summary["inherited"] == 1
            assert history("verify")["tokens"] == 2240
            cost = history("report", "--prices", "prices.toml")["total"]
            assert cost["estimated_nano_usd"] == 2600000 and cost["unpriced_tokens"] == 1160
            assert history("report")["by_provider"] == {"openai": 1160, "openrouter": 1080}
        db.execute("INSERT INTO session_message VALUES ('new','other','assistant',2,?,?,?)",
                   (now, now, json.dumps(dict(data, time=dict(completed=time.time_ns() // 1_000_000)))))
        db.commit()
        for kind, count in counts.items():
            expected[("opencode", "gpt-5", kind)] += count
            routes[("opencode", "gpt-5", "openrouter", kind)] += count
        check(1, "ai_tokens", expected)
        check(33, "ai_provider_tokens", routes, ("agent", "model", "provider", "type"))
        assert history("import", "--opencode-db", "PRIVATE.db")["accepted"] == 1
        assert history("verify")["tokens"] == 3320
        print("History replay added zero live tokens. One new completion added 1080.", flush=True)
        for name in ("http", "grpc"):
            assert b"PRIVATE" not in (work / (name + ".jsonl")).read_bytes()
        if args.recovery:
            # Keep the WAL writer open while the exporter is stopped. Reuse
            # the committed database, checkpoint directory and collectors.
            def stop_exporter():
                exporter = processes[-1]
                exporter.terminate()
                assert exporter.wait(timeout=8) == 0

            def complete(mid):
                at = time.time_ns() // 1_000_000
                oc_fixture.insert(db, mid, "other", oc_fixture.message(at, at))
                db.commit()

            stop_exporter()
            start("idle.log", str(args.binary.resolve()), "serve", "--config", "exporter.toml")
            start_time = time.monotonic()
            zero = {key: 0 for key in expected if key[0] == "opencode"}
            check(1, "ai_tokens", zero)
            check(31, "ai_recovered_tokens", {("opencode",): 0, ("codex",): 0}, ("agent",))
            print("Restart with no new writes added zero live and zero recovered.", flush=True)
            stop_exporter()
            recovered = {("opencode",): 1080, ("codex",): 0}
            complete("offline")
            start("resumed.log", str(args.binary.resolve()), "serve", "--config", "exporter.toml")
            start_time = time.monotonic()
            check(31, "ai_recovered_tokens", recovered, ("agent",))
            check(32, "ai_collector_recovery_records",
                  {(agent, result): int(agent == "opencode" and result == "recovered")
                   for agent in ("codex", "opencode")
                   for result in ("recovered", "undated", "outside_window")}, ("agent", "result"))
            check(1, "ai_tokens", zero)
            check(33, "ai_provider_tokens", {key: 0 for key in routes if key[0] == "opencode"},
                  ("agent", "model", "provider", "type"))
            complete("fresh")
            check(1, "ai_tokens", {k: counts[k[-1]] for k in zero})
            check(33, "ai_provider_tokens",
                  {key: counts[key[-1]] if key[2] == "openai" else 0
                   for key in routes if key[0] == "opencode"}, ("agent", "model", "provider", "type"))
            check(31, "ai_recovered_tokens", recovered, ("agent",))
            print("OpenCode recovered 1080 with zero live, then added one fresh 1080.", flush=True)
        db.close()
        logs = ["http.jsonl", "grpc.jsonl", "exporter.log"]
        if args.recovery:
            logs.extend(["idle.log", "resumed.log"])
        for name in logs:
            assert b"PRIVATE" not in (work / name).read_bytes(), name
        print("Verified OpenCode +1080 per route and independent Codex +80.", flush=True)
        return

    agy_model = "unknown" if args.headless else "gemini-4-neon-high"
    agy_total = 1631 if args.headless else 531
    agy_counts = ({"input": 1000, "cache_read": 600, "output": 21, "reasoning": 10}
                  if args.headless else {"input": 100, "cache_read": 400, "output_inclusive": 31})
    keys = [("claude", "demo", "input"), ("claude", "demo", "cache_read"),
            ("claude", "demo", "cache_write"), ("claude", "demo", "output"),
            ("codex", "gpt-5", "input"), ("codex", "gpt-5", "cache_read"),
            ("codex", "gpt-5", "output"), ("codex", "gpt-5", "reasoning")]
    codex_key = ("codex", "gpt-5", None)
    def usage(values, live=False, recovery=False):
        active = [key for key in keys if not recovery or key[0] != "codex"]
        expected = dict(zip(active, values, strict=True))
        expected.update({("agy", agy_model, kind): n if live else 0 for kind, n in agy_counts.items()})
        check(1, "ai_tokens", expected)

    def totals(reported, unclassified, live=False):
        extra = {("agy", "unknown", None): 1031 if live else 0} if args.headless else {}
        check(6, "ai_reported_tokens", {codex_key: reported, **extra})
        missing = {("agy", "unknown", None): 0} if args.headless else {}
        if not codex_native:
            missing[codex_key] = unclassified
        if missing:
            check(7, "ai_unclassified_tokens", missing)

    start_time = time.monotonic()
    if codex_native:
        keys[4:8] = [("codex", "gpt-5", "input_inclusive"), ("codex", "gpt-5", "output_inclusive")]
        usage([0]*len(keys))
        totals(0, None)
    else:
        usage([0, 0, 0, 0, 0, 0, 1, 0])
        totals(1, 0)
    assert cache_ratio() == [], "zero classified input must hide the ratio"

    # One bad quota pool and one regressing total have distinct outcomes.
    # The next valid fixture must still use the pre-regression baseline.
    with sources[1].open("a") as out:
        print(json.dumps(dict(type="event_msg", payload=dict(
            type="token_count", rate_limits=dict(limit_id="PRIVATE")))), file=out)
        print(json.dumps(codex(total_tokens=1)), file=out)
    by_reason = ("agent", "reason")
    check(21, "ai_collector_accounting_exclusions", {("codex", "counter_regression"): 1}, by_reason)
    check(22, "ai_collector_quota_rejections", {("codex", "unknown_bucket"): 1}, by_reason)
    check(None, "ai_collector_accounting_discrepancies",
          {("claude",): 0, ("codex",): 1, ("agy",): 0}, ("agent",))
    start_time = time.monotonic()
    append(fixture(1, 200 if codex_native else 201))
    append(fixture(1, 200 if codex_native else 201))
    reset = int(time.time()) + 3600
    status = dict(session_id="PRIVATE", rate_limits=dict(
        five_hour=dict(used_percentage=23.5, resets_at=reset),
        seven_day=dict(used_percentage=75, resets_at=reset),
        spend_limit=dict(period="PRIVATE")))
    subprocess.run([initial, "claude-quota", "--directory", work / "quota"],
                   input=json.dumps(status).encode(), check=True, cwd=work)
    deadline = datetime.datetime.fromtimestamp(reset, datetime.timezone.utc).isoformat()
    agy_status = dict(session_id="PRIVATE", quota={
        "gemini-5h": dict(remaining_fraction=0, reset_time=deadline),
        "gemini-weekly": dict(remaining_fraction=0.9378, reset_time=deadline),
        "3p-5h": dict(disabled=True),
        "3p-weekly": dict(remaining_amount=12.5, reset_time=deadline),
        "PRIVATE": dict(remaining_fraction=0.8),
    })
    subprocess.run([initial, "agy-quota", "--directory", work / "agy-quota"],
                   input=json.dumps(agy_status).encode(), check=True, cwd=work)
    quota = dict(type="event_msg", timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                 payload=dict(type="token_count", rate_limits=dict(
                     limit_id="codex", primary=dict(used_percent=65, window_minutes=10080, resets_at=reset),
                     secondary=dict(used_percent=25, window_minutes=300, resets_at=reset))))
    with sources[1].open("a") as out:
        for _ in range(2):
            if not codex_native:
                print(json.dumps(codex(total_tokens=1738)), file=out)
            print(json.dumps(dict(type="event_msg", timestamp=quota["timestamp"],
                                  payload=dict(type="task_complete", turn_id="demo"))), file=out)
            print(json.dumps(quota), file=out)
    # File observations still supply diagnostics in native mode. The
    # warm-up duplicates the original Claude and agy observations.
    copies = 1 if codex_native else 2
    check(23, "ai_collector_duplicates_suppressed",
          {("claude",): copies, ("codex",): 2 if codex_native else 3, ("agy",): copies},
          ("agent",))
    if args.native:
        native(True)
    if codex_native:
        usage([400, 600, 25, 80, 1000, 80], live=True)
        totals(1080, None, live=True)
        check(11, "ai_included_tokens", {("codex", "gpt-5", kind): n for kind, n in
                                         [("cache_read", 600), ("cache_write", 0), ("reasoning", 30)]})
    else:
        usage([400, 600, 25, 80, 400, 600, 51, 30], live=True)
        totals(1118, 37, live=True)
    if args.session_check:
        for i in range(2):
            values = []
            end = str(time.time_ns())
            for kind, seconds in [("cli", 60.25), ("user", 3.5)]:
                attrs = [dict(key=k, value=dict(stringValue=v)) for k, v in
                         [("session.id", "one"), ("type", kind)]]
                values.append(dict(attributes=attrs, asDouble=10 + i * seconds,
                                   startTimeUnixNano=str(origin), timeUnixNano=end))
            metric = dict(name="claude_code.active_time.total", unit="s",
                          sum=dict(isMonotonic=True, aggregationTemporality=2, dataPoints=values))
            batch = dict(resourceMetrics=[dict(scopeMetrics=[dict(metrics=[metric])])])
            read(f"http://{LOCAL}:{ingest}/v1/metrics", batch)
            check(35, "ai_active_time_seconds", {("claude", "cli"): 60.25 if i else 0, ("claude", "user"): 3.5 if i else 0},
                  ("agent", "type"))
        for panel, suffix, value in [(36, "utilization_ratio", .65), (37, "window_tokens", 100000),
                                     (38, "used_tokens", 65000), (39, "remaining_tokens", 35000)]:
            check(panel, "ai_context_" + suffix, {("claude", "demo"): value}, ("agent", "model"), gauge=True)
        print("Verified Claude active time and busiest session context on both transports.")
    remaining = {
        ("codex", "primary", "local", "weekly"): 0.35,
        ("codex", "secondary", "local", "five_hour"): 0.75,
        ("claude", "five_hour", "local", "five_hour"): 0.765,
        ("claude", "seven_day", "local", "weekly"): 0.25,
        ("agy", "gemini-5h", "local", "five_hour"): 0,
        ("agy", "gemini-weekly", "local", "weekly"): 0.9378,
    }
    dimensions = ("agent", "bucket", "scope", "window")
    check(8, "ai_quota_remaining_ratio", remaining, dimensions, gauge=True)
    if codex_native:
        # Append to an already tracked second file after the first has won.
        # Wait for the delayed row at every destination before checking health.
        earlier = datetime.datetime.fromisoformat(quota["timestamp"]) - datetime.timedelta(seconds=5)
        late = dict(type="event_msg", timestamp=earlier.isoformat(), payload=dict(
            type="token_count", rate_limits=dict(limit_id="codex", primary=dict(
                used_percent=60, window_minutes=10080, resets_at=reset))))
        with delayed.open("a") as out:
            print(json.dumps(late), file=out)
        check(None, "ai_collector_records_processed",
              {("codex",): 12, ("claude",): 3, ("agy",): 3}, ("agent",))
        features = {"claude": ["tokens", "quota"], "agy": ["tokens", "quota"],
                    "codex": ["tokens", "quota", "sessions", "turns", "native_otlp"]}
        check(None, "ai_collector_feature_up",
              {(a, f): 1 for a, names in features.items() for f in names},
              ("agent", "feature"), gauge=True)
        check(22, "ai_collector_quota_rejections", {("codex", "unknown_bucket"): 1}, by_reason)
        check(8, "ai_quota_remaining_ratio", remaining, dimensions, gauge=True)
    available = dict.fromkeys(remaining, 1)
    available[("agy", "3p-weekly", "local", "weekly")] = 1
    disabled = ("agy", "3p-5h", "local", "five_hour")
    check(15, "ai_quota_available", {**available, disabled: 0}, dimensions, gauge=True)
    unit_dimensions = ("agent", "bucket", "scope", "unit", "window")
    amounts = {("agy", "3p-weekly", "local", "unspecified", "weekly"): 12.5}
    check(16, "ai_quota_remaining_units", amounts, unit_dimensions, gauge=True)
    check(17, "ai_quota_disabled", {**{k: 0 for k in available if k[0] == "agy"}, disabled: 1},
          dimensions, gauge=True)
    check(None, "ai_quota_exhausted", {k: int(remaining.get(k) == 0) for k in available},
          dimensions, gauge=True)
    check(None, "ai_quota_reset_timestamp_seconds", dict.fromkeys(available, reset),
          dimensions, gauge=True)
    check(None, "ai_quota_window_duration_seconds",
          {k: 18000 if k[-1] == "five_hour" else 604800 for k in available}, dimensions, gauge=True)
    if args.forecast:
        check(34, "ai_forecast_recorder_up", {(): 1}, (), gauge=True)
        # A full recorder must preserve working quota collection.
        log = work / "trend/observations.jsonl"
        with log.open("ab") as out:
            out.truncate(4 * 1024 * 1024)
        status["rate_limits"]["five_hour"]["used_percentage"] = 55
        subprocess.run([initial, "claude-quota", "--directory", work / "quota"],
                       input=json.dumps(status).encode(), check=True, cwd=work)
        check(34, "ai_forecast_recorder_up", {(): 0}, (), gauge=True)
        remaining[("claude", "five_hour", "local", "five_hour")] = 0.45
        check(8, "ai_quota_remaining_ratio", remaining, dimensions, gauge=True)
        assert log.stat().st_size == 4 * 1024 * 1024
        print("Forecast recorder 1 → 0 at capacity. Fresh Claude quota 45%.", flush=True)

    def by_agent(panel):
        return {f["schema"]["fields"][-1]["labels"]["agent"]: f["data"]["values"][-1][-1]
                for f in frames(queries[panel]) if f["data"]["values"] and f["data"]["values"][-1]}

    def health(agy):
        expected = {"claude": 1, "codex": 1, "agy": agy}
        check(2, "ai_collector_up", {(agent,): v for agent, v in expected.items()},
              ("agent",), gauge=True)
        wait(lambda: by_agent(41) == expected, "token health panel")

    health(1)
    # Quiet scans stay current. Undated agy usage must not invent an event age.
    scans = by_agent(4)
    assert set(scans) == {"agy", "codex", "claude"} and all(0 <= v < 60 for v in scans.values())
    events = by_agent(42)
    assert "agy" not in events and 0 <= events["claude"] < 120
    if not args.hold:
        unavailable = sources[2].rename(work / "unavailable")
        try:
            health(0)
        finally:
            unavailable.rename(sources[2])
        health(1)

    check(12, "ai_estimated_cost_usd", {("claude", "demo", kind): n for kind, n in
                                        [("input", 0.001), ("output", 0.001),
                                         ("cache_read", 0.00015), ("cache_write", 0.0001)]})
    check(13, "ai_unpriced_tokens", {codex_key: 1080 if codex_native else 1118,
                                      ("agy", agy_model, None): agy_total})
    check(9, "ai_sessions_started", {("codex",): 1}, ("agent",))
    check(10, "ai_turns", {("codex",): 1}, ("agent",))
    if args.codex_gaps:
        # The last detailed reading included 201 output. Even after a total-
        # only update, 1,600 input cannot fit in 1,770 reported tokens.
        with sources[1].open("a") as out:
            for row in [codex(input_tokens=1600, total_tokens=1770),
                        codex(input_tokens=1530, output_tokens=241, total_tokens=1771)]:
                print(json.dumps(row), file=out)
        check(21, "ai_collector_accounting_exclusions",
              {("codex", "counter_regression"): 1, ("codex", "invalid_total"): 1}, by_reason)
        totals(1151, 70, live=True)

        def ledger(*command):
            return json.loads(subprocess.check_output([initial, *command], cwd=work))

        assert ledger("import", "--codex", "codex")["ambiguous"] == 2
        assert ledger("import", "--codex", "codex")["rows"] == 0
        assert ledger("verify")["tokens"] == 1151
        with sources[1].open("a") as out:
            for _ in range(2):
                print(json.dumps(codex(input_tokens=1530, output_tokens=321, total_tokens=1851)), file=out)
        keys.extend([("codex", "gpt-5", "input_inclusive"), ("codex", "gpt-5", "output_inclusive")])
        usage([400, 600, 25, 80, 400, 600, 51, 30, 0, 80], live=True)
        totals(1231, 70, live=True)
        assert ledger("import", "--codex", "codex")["accepted"] == 1
        assert ledger("verify")["tokens"] == 1231
        print("Verified Codex +80 after sparse recovery and replay, 1,231 reported.", flush=True)

        # Input and output arrive separately. At total 100 they account for
        # at most 70. Rotate to a new session, then wait for the rejected
        # 110 before appending live usage beyond the replacement baseline.
        replacement = work / "new-session"
        with replacement.open("w") as out:
            for row in [dict(type="session_meta", payload=dict(id="separate")),
                        dict(type="turn_context", payload=dict(model="gpt-5")),
                        codex(total_tokens=100), codex(input_tokens=50), codex(output_tokens=20),
                        codex(total_tokens=110, input_tokens=60, output_tokens=30)]:
                print(json.dumps(row), file=out)
        replacement.replace(sources[1])
        check(21, "ai_collector_accounting_exclusions",
              {("codex", "counter_regression"): 1, ("codex", "invalid_total"): 2}, by_reason)
        assert ledger("import", "--codex", "codex")["ambiguous"] == 1
        assert ledger("verify")["tokens"] == 1231
        with sources[1].open("a") as out:
            for output in (40, 50):
                print(json.dumps(codex(total_tokens=80 + output, input_tokens=50,
                                       output_tokens=output)), file=out)
        # Output advanced by 30. Only the final 10 have an adjacent total.
        totals(1241, 70, live=True)
        assert ledger("import", "--codex", "codex")["accepted"] == 2
        assert ledger("import", "--codex", "codex")["rows"] == 0
        assert ledger("verify")["tokens"] == 1261
        # The current filename contains only the second generation. Replaying
        # it must neither discard the earlier 1,231 nor credit the live SDK.
        diff = ledger("recheck-history", "--codex", "codex")
        assert diff["stored"]["tokens"] == 1261 and diff["replayed"]["tokens"] == 30
        assert diff["token_delta"] == -1231 and diff["save_blockers"] == ["source_boundary"]
        assert ledger("verify")["tokens"] == 1261
        usage([400, 600, 25, 80, 400, 600, 51, 30, 0, 110], live=True)
        print("Verified Codex +30 output, +10 reported and zero replay rows.", flush=True)
    def coverage(value):
        check(None, "ai_input_breakdown_complete", {("claude",): value}, ("agent",), gauge=True)

    coverage(0 if args.native == "claude" else 1)
    if args.native == "claude":
        assert cache_ratio() == [], "independent native streams cannot prove aligned observations"
    else:
        wait(lambda: cache_ratio() == [600 / 1025], "complete Claude input breakdown")
        if not args.hold:
            # Earlier complete rows leave all three series present. A later
            # missing write count makes the combined denominator unknown.
            partial = fixture(2, 0)[0]
            del partial["message"]["usage"]["cache_creation_input_tokens"]
            with sources[0].open("a") as out:
                print(json.dumps(partial), file=out)
            wait(lambda: any(f["data"]["values"][-1][-1] == 1200 for f in frames(
                'ai_tokens_total{agent="claude",type="cache_read"}')), "second Claude request")
            coverage(0)
            assert cache_ratio() == [], "missing cache creation must hide the ratio"
    # The gauge describes the previous export. Use consecutive snapshots
    # after the fixture settles and count decoded points independently.
    def snapshot_size(transport):
        lines = (work / (transport + ".jsonl")).read_text().splitlines()
        sizes = [sum(len(kind["dataPoints"]) for r in json.loads(line)["resourceMetrics"]
                     for scope in r["scopeMetrics"] for metric in scope["metrics"]
                     for kind in metric.values() if isinstance(kind, dict) and "dataPoints" in kind)
                 for line in lines[-2:]]
        return sizes[0] if len(sizes) == 2 and sizes[0] == sizes[1] else None

    sizes = {(name,): wait(lambda: snapshot_size(name), name + " stable point count")
             for name in ("http", "grpc")}
    check(None, "ai_exporter_snapshot_points", sizes, ("destination",), gauge=True)
    amount = "1080" if codex_native else "1117 (37 unclassified)"
    if args.codex_gaps:
        amount = "1260 (70 unclassified)"
    print(f"Verified Claude +1105, Codex +{amount}, agy +{agy_total}", ui + "/d/agent-live", flush=True)
    if args.recovery:
        # Exercise the actual restart path. Reuse the collectors, dashboard,
        # checkpoint directory and scrape port, without changing the inputs.
        original = processes[-1]
        original.terminate()
        assert original.wait(timeout=8) == 0
        rows = fixture(3, 0)
        rows[1] = codex(total_tokens=1775)  # Last accepted total was 1738.
        for row in rows:
            row["timestamp"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
        append(rows)
        append(rows)
        with sources[0].open("a") as out:
            for idx, stamp in [(4, None), (5, "2001-01-01T00:00:00Z")]:
                row = fixture(idx, 0)[0]
                row["timestamp"] = stamp
                print(json.dumps(row), file=out)
        if args.upgrade_from:
            subprocess.run([args.binary.resolve(), "doctor", "--config", "exporter.toml"],
                           check=True, cwd=work)
        start("resumed.log", str(args.binary.resolve()), "serve", "--config", "exporter.toml")
        start_time = time.monotonic()
        check(31, "ai_recovered_tokens", {("claude",): 1105, ("codex",): 37, ("agy",): 531},
              ("agent",))
        records = {(agent, result): int(result == "recovered" or agent == "claude")
                   for agent in ("claude", "codex", "agy")
                   for result in ("recovered", "undated", "outside_window")}
        check(32, "ai_collector_recovery_records", records, ("agent", "result"))
        usage([0]*4, recovery=True)
        totals(0, 0)
        print("Verified recovery of 1105, 37 and 531 with zero live usage.", flush=True)

        # The status line snapshots survive restart. When the last absolute
        # balance becomes a fraction, Grafana returns an empty data frame.
        check(16, "ai_quota_remaining_units", amounts, unit_dimensions, gauge=True)
        update = {"quota": {"3p-weekly": dict(remaining_fraction=0.2, reset_time=deadline),
                            "gemini-weekly": dict(remaining_fraction=0.9378),
                            "gemini-5h": dict(disabled=True)}}
        subprocess.run([args.binary.resolve(), "agy-quota", "--directory", work / "agy-quota"],
                       input=json.dumps(update).encode(), check=True, cwd=work)
        restored = {k: v for k, v in remaining.items() if k[0] != "codex" and k[1] != "gemini-5h"}
        restored[("agy", "3p-weekly", "local", "weekly")] = 0.2
        check(8, "ai_quota_remaining_ratio", restored, dimensions, gauge=True)
        check(16, "ai_quota_remaining_units", {}, unit_dimensions, gauge=True)
        check(None, "ai_quota_reset_timestamp_seconds",
              {k: reset for k in restored if k[1] != "gemini-weekly"}, dimensions, gauge=True)

        # A replacement file declares a fork but omits its logical parent ID.
        # The copied 80 -> 100 snapshots must not refresh quota or earn credit.
        replacement = work / "child"
        header = dict(type="session_meta", ordinal=30, payload=dict(
            id="child", history_mode="paginated", forked_from_ordinal_exclusive=30,
            history_base=dict(thread_id="demo", end_ordinal_exclusive=30)))
        replacement.write_text(json.dumps(header) + "\n")
        replacement.replace(sources[1])
        wait(lambda: 'ai_collector_records_processed_total{agent="codex"} 3\n'
             in read(metrics, token=scrape_token), "replacement header")
        with sources[1].open("a") as out:
            for ordinal, n in [(16, 80), (17, 100)]:
                row = codex(total_tokens=n)
                row.update(ordinal=ordinal, timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat())
                row["payload"]["rate_limits"] = quota["payload"]["rate_limits"]
                print(json.dumps(row), file=out)
        check(21, "ai_collector_accounting_exclusions", {("codex", "ambiguous_inheritance"): 2},
              by_reason)
        totals(0, 0)
        check(8, "ai_quota_remaining_ratio", restored, dimensions, gauge=True)

        # A newline ends an unreadable header. The previous owner cannot
        # claim either the next two token deltas or the child's quota.
        owner = dict(type="session_meta", payload=dict(id="parent"))
        replacement.write_text(json.dumps(owner) + "\n" + json.dumps(codex(total_tokens=80)) + "\n")
        replacement.replace(sources[1])
        wait(lambda: 'ai_collector_records_processed_total{agent="codex"} 7\n'
             in read(metrics, token=scrape_token), "parent baseline")
        with sources[1].open("a") as out:
            print('{"type":"session_meta","payload":{"forked_from_id":"parent",', file=out)
            for n in (100, 115):
                row = codex(total_tokens=n)
                row["timestamp"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
                row["payload"]["rate_limits"] = quota["payload"]["rate_limits"]
                print(json.dumps(row), file=out)
        check(21, "ai_collector_accounting_exclusions", {("codex", "ambiguous_inheritance"): 4},
              by_reason)
        totals(0, 0)
        check(8, "ai_quota_remaining_ratio", restored, dimensions, gauge=True)

        # Confirm that the upgraded writer still counts fresh usage exactly once.
        fresh = fixture(6, 0)[0]
        with sources[0].open("a") as out:
            for _ in range(2):
                print(json.dumps(fresh), file=out)
        usage([400, 600, 25, 80], recovery=True)
        print("Verified one fresh Claude increment of 1105 after restart.", flush=True)
        if args.rotation_retry:
            # Only the temporary state's cursor insert fails. Its prior
            # identity writes must also roll back until the retry succeeds.
            checkpoint = sqlite3.connect(work / "state/live.sqlite")
            try:
                checkpoint.execute("""CREATE TRIGGER fail_rotation BEFORE INSERT ON cursors
                                    BEGIN SELECT RAISE(ABORT, 'synthetic'); END""")
                historical = json.dumps(fixture(7, 0)[0])
                partial = json.dumps(fixture(8, 0)[0])
                replacement.write_text(historical + "\n" + partial)
                replacement.replace(sources[0])
                up = 'ai_collector_up{agent="claude"} '
                wait(lambda: up + "0" in read(metrics, token=scrape_token).splitlines(), "rejected checkpoint")
                fresh = json.dumps(fixture(9, 0)[0])
                with sources[0].open("a") as out:
                    out.write("\n" + (fresh + "\n") * 2)
                usage([400, 600, 25, 80], recovery=True)
                checkpoint.execute("DROP TRIGGER fail_rotation")
            finally:
                checkpoint.close()
            wait(lambda: up + "1" in read(metrics, token=scrape_token).splitlines(), "resumed checkpoint")
            usage([800, 1200, 50, 160], recovery=True)
            check(31, "ai_recovered_tokens", {("claude",): 1105, ("codex",): 37, ("agy",): 531},
                  ("agent",))
            print("Verified one additional Claude +1105 after rotation and checkpoint failure.", flush=True)
    if args.hold:
        input("Press Enter to stop the temporary stack. ")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=HERE.parent / "target/release/agent-usage-exporter")
    parser.add_argument("--grafana-home", type=Path, required=True)
    parser.add_argument("--alloy", action="store_true")
    parser.add_argument("--codex-gaps", action="store_true",
                        help="check sparse Codex counters, history replay and the next live increment")
    parser.add_argument("--forecast", action="store_true",
                        help="verify forecast recorder health before and after reaching the file cap")
    parser.add_argument("--headless", action="store_true")
    parser.add_argument("--native", nargs="?", const="claude", choices=["claude", "codex", "gemini"])
    parser.add_argument("--hold", action="store_true")
    parser.add_argument("--shared-history", action="store_true",
                        help="also replay the OpenCode fixture into disposable PostgreSQL and hybrid stores")
    parser.add_argument("--opencode", action="store_true",
                        help="exercise two OpenCode providers with the same model alongside Codex")
    parser.add_argument("--stale-step", action="store_true",
                        help="with OpenCode, repair a stale completion in place after checking every sink")
    parser.add_argument("--codex-spawn", action="store_true",
                        help="test the materialized Codex subagent instead of a standalone session")
    parser.add_argument("--check-activity", action="store_true",
                        help="also require the post-RC1 OpenCode provider and reader dashboard fields")
    parser.add_argument("--session-check", action="store_true",
                        help="with --native claude, verify active seconds and two contexts")
    parser.add_argument("--rotation-retry", action="store_true",
                        help="exercise a failed cursor write during Claude file replacement after recovery")
    parser.add_argument("--recovery", action="store_true",
                        help="restart the file exporter and verify recovery separately from live usage")
    parser.add_argument("--upgrade-from", type=Path,
                        help="start recovery test with a previous executable before switching to --binary")
    args = parser.parse_args()
    if args.codex_gaps and (args.opencode or args.native or args.recovery or args.hold):
        parser.error("--codex-gaps requires the automated three-agent file test without restart")
    if args.stale_step and (not args.opencode or args.upgrade_from):
        parser.error("--stale-step requires --opencode and a single build with stale step checks")
    if args.codex_spawn and (not args.opencode or args.upgrade_from):
        parser.error("--codex-spawn requires --opencode and a single build with subagent support")
    if args.check_activity and (not args.opencode or args.upgrade_from):
        parser.error("--check-activity requires --opencode with a single post-RC1 build")
    if args.opencode and (args.native or args.headless or args.hold):
        parser.error("--opencode requires the automated OpenCode and Codex file test")
    if args.forecast and (args.opencode or args.recovery or args.hold or args.native or args.headless):
        parser.error("--forecast requires the automated three-agent file test")
    if args.session_check and args.native != "claude":
        parser.error("--session-check requires --native claude")
    if args.rotation_retry and (not args.recovery or args.opencode):
        parser.error("--rotation-retry requires the three-agent --recovery exercise")
    if args.upgrade_from and not args.recovery:
        parser.error("--upgrade-from requires --recovery")
    if args.recovery and (args.native or args.headless or args.hold):
        parser.error("--recovery requires the automated file test")
    if args.shared_history and not args.opencode:
        parser.error("--shared-history requires --opencode")
    with tempfile.TemporaryDirectory() as directory:
        processes = []
        try:
            run(Path(directory), processes, args)
        except Exception:
            for log in Path(directory).glob("*.log"):
                print(log.name, "log content omitted", log.stat().st_size, "bytes")
            raise
        finally:
            for process in reversed(processes):
                process.terminate()
            for process in processes:
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
