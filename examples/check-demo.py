"""Check a newly provisioned demo through Grafana, then append one retry."""
import argparse
import json
import time
import urllib.error
import urllib.request
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("directory", type=Path)
parser.add_argument("--grafana-port", type=int, default=3000)
args = parser.parse_args()
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
base = f"http://127.0.0.1:{args.grafana_port}"


def get(path, body=None):
    data = json.dumps(body).encode() if body else None
    request = urllib.request.Request(base + path, data=data, headers={"Content-Type": "application/json"})
    with client.open(request, timeout=3) as response:
        return json.load(response)


def check(expected):
    deadline = time.monotonic() + 75
    while time.monotonic() < deadline:
        try:
            panels = get("/api/dashboards/uid/agent-live")["dashboard"]["panels"]
            expr = next(p for p in panels if p["id"] == 1)["targets"][0]["expr"]
            response = get("/api/ds/query", {
                "from": "now-2m", "to": "now",
                "queries": [{"refId": "A", "datasource": {"type": "prometheus", "uid": "agent-prom"},
                             "expr": expr, "instant": True, "range": False, "intervalMs": 2000}],
            })
            for frame in response["results"]["A"]["frames"]:
                labels = frame["schema"]["fields"][-1]["labels"]
                if labels.get("type") == "output" and labels.get("agent") == "claude":
                    if frame["data"]["values"][-1][-1] == expected:
                        print("Grafana Claude output matched", expected)
                        return
        except (OSError, urllib.error.URLError, KeyError, ValueError, IndexError):
            pass
        time.sleep(1)
    raise RuntimeError("Grafana did not converge to the expected demo value")


check(0)
path = args.directory / "claude.jsonl"
if path.is_symlink() or not path.is_file():
    raise RuntimeError("Expected the generated demo file")
row = {"type": "assistant", "requestId": "demo-live",
       "message": {"id": "demo-live", "model": "demo", "usage": {"output_tokens": 80}}}
with path.open("a") as out:
    out.write((json.dumps(row) + "\n") * 2)
check(80)
