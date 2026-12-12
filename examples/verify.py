"""Disposable loopback test. Requires the release binary and four local tools."""
import argparse
import json
import os
import secrets
import shutil
import socket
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


def read(url, payload=None):
    req = urllib.request.Request(url)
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
    scrape, prom, graf, alloy, http, grpc, ingest, rh, rg = ports(9)
    backend = f"http://{LOCAL}:{prom}"
    ui = f"http://{LOCAL}:{graf}"
    metrics = f"http://{LOCAL}:{scrape}/metrics"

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
    (work / "prom.yml").write_text("scrape_configs: []\n")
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
    receiver = []
    if args.native:
        # Feed the same intervals down both transports to test replay suppression.
        token = secrets.token_hex(32)
        auth = work / "auth"
        auth.touch(mode=0o600)
        auth.write_text(token)
        receiver = ["--receive-http", str(rh), "--receive-grpc", str(rg),
                    "--receiver-token-file", "auth"]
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
        start("sender.log", "otelcol", "--config=sender.yml", DEMO_TOKEN=token)

    def native(value):
        attrs = [dict(key=k, value=dict(stringValue=v)) for k, v in
                 [("session.id", "synthetic"), ("type", "output"), ("model", "demo")]]
        point = dict(attributes=attrs, asInt=str(value), startTimeUnixNano=str(origin),
                     timeUnixNano=str(time.time_ns()))
        metric = dict(name="claude_code.token.usage", unit="tokens",
                      sum=dict(isMonotonic=True, aggregationTemporality=2, dataPoints=[point]))
        batch = dict(resourceMetrics=[dict(scopeMetrics=[dict(metrics=[metric])])])
        wait(lambda: read(f"http://{LOCAL}:{ingest}/v1/metrics", batch), "sender")
        target = 2 if value == 120 else 4
        wait(lambda: f'ai_exporter_metrics_received_total{{source="otlp"}} {target}' in read(metrics),
             "matched native input on both transports")

    start("prom.log", "prometheus", "--config.file=prom.yml",
          f"--web.listen-address={LOCAL}:{prom}", "--web.enable-remote-write-receiver")
    start("collector.log", "otelcol", "--config=collector.yml")
    start("alloy.log", "alloy", "run", "--disable-reporting",
          f"--server.http.listen-addr={LOCAL}:{alloy}", "config.alloy")
    start("grafana.log", "grafana", "server", "--homepath", str(args.grafana_home.resolve()),
          GF_SERVER_HTTP_ADDR=LOCAL, GF_SERVER_HTTP_PORT=str(graf),
          GF_PATHS_DATA=str(work / "data-gf"), GF_PATHS_LOGS=str(work / "logs"),
          GF_PATHS_PLUGINS=str(work / "plugins"), GF_PATHS_PROVISIONING=str(work / "provisioning"),
          GF_ANALYTICS_REPORTING_ENABLED="false", GF_ANALYTICS_CHECK_FOR_UPDATES="false",
          GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES="false", GF_PLUGINS_PREINSTALL_DISABLED="true",
          GF_AUTH_ANONYMOUS_ENABLED="true", GF_AUTH_ANONYMOUS_ORG_ROLE="Viewer",
          GF_SECURITY_ADMIN_PASSWORD=secrets.token_hex(32))
    sources = [work / agent for agent in ("claude", "codex", "agy")]

    def append(rows):
        for path, row in zip(sources, rows, strict=True):
            with path.open("a") as out:
                print(json.dumps(row), file=out)

    def fixture(idx, total):
        return [
            dict(type="assistant", requestId=f"r{idx}", message=dict(
                id=f"m{idx}", model="demo", usage=dict(output_tokens=80))),
            dict(type="event_msg", payload=dict(type="token_count", info=dict(
                total_token_usage=dict(output_tokens=total, reasoning_output_tokens=0)))),
            dict(type="PLANNER_RESPONSE", step_index=idx, status="DONE", source="MODEL",
                 output_tokens=31),
        ]

    sources[1].write_text('{"type":"session_meta","payload":{"id":"demo"}}\n'
                          '{"type":"turn_context","payload":{"model":"gpt-5"}}\n')
    append(fixture(0, 120))
    start("exporter.log", str(args.binary.resolve()), "serve", "--state-dir", "state",
          "--claude", "claude", "--codex", "codex", "--agy", "agy", "--conversation", "demo",
          "--port", str(scrape), "--otlp-http", str(http), "--otlp-grpc", str(grpc),
          "--poll-ms", "100", "--export-ms", "500", *receiver)
    wait(lambda: sum(line.startswith("ai_collector_up{") and line.endswith(" 1")
                     for line in read(metrics).splitlines()) == 3, "sources")
    origin = time.time_ns()
    if args.native:
        native(120)
    # Warm up a previously absent Codex series, then measure the next 80.
    append(fixture(0, 121))
    dashboard = wait(lambda: json.loads(read(ui + "/api/dashboards/uid/agent-live"))["dashboard"],
                     "provisioned dashboard")
    query = dashboard["panels"][0]["targets"][0]["expr"]

    def check(expected):
        def raw():
            data = read(metrics).splitlines()
            return all(f'ai_tokens_total{{agent="{a}",model="{m}",type="{t}"}} {n}' in data
                       for (a, m, t), n in expected.items())

        def labels(item):
            return tuple(item[k] for k in ("agent", "model", "type"))

        def stored():
            result = json.loads(read(backend + "/api/v1/query?" + urllib.parse.urlencode(
                {"query": query})))["data"]["result"]
            return {labels(r["metric"]): int(r["value"][1]) for r in result} == expected

        def panel():
            response = read(ui + "/api/ds/query", dict(
                queries=[dict(refId="A", datasource=dict(type="prometheus", uid="agent-prom"),
                              expr=query, instant=True, range=False, intervalMs=1000)],
                **{"from": "now-5m", "to": "now"}))
            frames = json.loads(response)["results"]["A"]["frames"]
            return {labels(f["schema"]["fields"][-1]["labels"]):
                    f["data"]["values"][-1][-1] for f in frames} == expected

        def collector(transport):
            lines = (work / (transport + ".jsonl")).read_text().splitlines()
            batch = json.loads(lines[-1])
            return {labels({a["key"]: a["value"]["stringValue"] for a in p["attributes"]}):
                    int(p["asInt"]) for r in batch["resourceMetrics"] for s in r["scopeMetrics"]
                    for m in s["metrics"] if m["name"] == "ai_tokens"
                    for p in m["sum"]["dataPoints"]} == expected

        for name, fn in [("raw", raw), ("Prometheus", stored), ("Grafana", panel),
                         ("HTTP", lambda: collector("http")), ("gRPC", lambda: collector("grpc"))]:
            wait(fn, name)
            print(name, "matched", round(time.monotonic() - start_time, 2), "s", flush=True)

    keys = [("claude", "demo", "output"), ("codex", "gpt-5", "output"),
            ("codex", "gpt-5", "reasoning"), ("agy", "unknown", "output_inclusive")]
    start_time = time.monotonic()
    check(dict(zip(keys, [0, 1, 0, 0], strict=True)))
    start_time = time.monotonic()
    append(fixture(1, 201))
    append(fixture(1, 201))
    if args.native:
        native(200)
    check(dict(zip(keys, [80, 81, 0, 31], strict=True)))
    print("Verified deltas 80, 80, 0, 31", ui + "/d/agent-live", flush=True)
    if args.hold:
        input("Press Enter to stop the temporary stack. ")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=HERE.parent / "target/release/ai-exporter")
    parser.add_argument("--grafana-home", type=Path, required=True)
    parser.add_argument("--native", action="store_true")
    parser.add_argument("--hold", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        processes = []
        try:
            run(Path(directory), processes, args)
        except Exception:
            for log in Path(directory).glob("*.log"):
                print(log.name, log.read_text()[-600:] if not args.native else "private log omitted")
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
