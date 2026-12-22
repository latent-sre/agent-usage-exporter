"""Exercise the measurement boundary using disposable loopback responders."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Thread
from unittest.mock import patch

from local_inference import measure


class Reply(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert request["stream"] is False and "Authorization" not in self.headers
        if request["model"] == "redirect":
            self.send_response(307)
            self.send_header("Location", "/never")
            self.end_headers()
            return
        if self.path == "/api/generate":
            payload = dict(done=True, eval_count=3, response="PRIVATE")
        else:
            assert self.path == "/v1/chat/completions"
            payload = dict(choices=[dict(finish_reason="stop", message=dict(content="PRIVATE"))],
                           usage=dict(prompt_tokens=12, completion_tokens=3))
        if request["model"] == "malformed":
            payload["eval_count"] = True
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(payload).encode())


def check(port, root):
    tool = Path(__file__).with_name("local_inference.py")
    binary = Path(sys.argv[1]).resolve()
    for runtime, model in (("llama_cpp", "demo"), ("ollama", "demo"), ("ollama", "malformed"),
                           ("llama_cpp", "redirect")):
        sample = root / (runtime + model)
        cmd = [sys.executable, "-B", tool, "--runtime", runtime, "--port", str(port),
               "--model", model, "--requests", "2", "--idle-seconds", "1", "--samples", sample]
        result = subprocess.run(cmd, capture_output=True, timeout=10)
        assert b"PRIVATE" not in result.stdout + result.stderr
        if model != "demo":
            assert result.returncode != 0 and not result.stdout
            continue
        assert result.returncode == 0
        path = root / "trial.json"
        path.touch(mode=0o600)
        path.write_bytes(result.stdout)
        data = json.loads(subprocess.check_output([binary, "energy", "--measurements", path]))
        assert data["meter"] == "unavailable"
        assert [row["parallelism"] for row in data["runs"]] == [1, 2]
        for group in data["runs"]:
            assert group["output_tokens"] == 6
            assert group["input_tokens"] == (24 if runtime == "llama_cpp" else None)
            assert group["electricity_nano_usd"] is None and group["measured_joules"] is None
        for phase in ("serial", "concurrent"):
            observations = (sample / (phase + ".jsonl")).read_bytes()
            assert len(observations.splitlines()) == 2 and b"PRIVATE" not in observations
            assert all(json.loads(line)["output_tokens"] == 3 for line in observations.splitlines())


def counter():
    with patch("time.monotonic_ns", side_effect=[0, 1_000_000] * 3):
        for end in [0, 100, 250]:
            readings = iter([100, end])
            window, _ = measure(lambda: [], lambda: next(readings))
            assert window["elapsed_us"] == 1000
            if end > 100:
                assert window["energy_uj"] == 150 and window["covered_us"] == 1000
            else:
                assert "energy_uj" not in window


if __name__ == "__main__":
    counter()
    with ThreadingHTTPServer(("127.0.0.1", 0), Reply) as server, tempfile.TemporaryDirectory() as tmp:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            check(server.server_port, Path(tmp))
        finally:
            server.shutdown()
            worker.join()
    print("Both loopback formats, redaction, invalid counts, redirects and meter resets passed")
