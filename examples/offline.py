"""Linux-only synthetic privacy and disk-pressure regression in a private namespace."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
import urllib.request


def sandbox(binary):
    subprocess.run([
        "bwrap", "--unshare-net", "--die-with-parent", "--clearenv",
        "--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib",
        "--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--dev", "/dev",
        "--ro-bind", str(binary.resolve()), "/exporter",
        "--ro-bind", str(Path(__file__).resolve()), "/offline.py",
        "--perms", "0700", "--size", "1048576", "--tmpfs", "/work",
        "--tmpfs", "/tmp", "--chdir", "/work", "/usr/bin/python3", "/offline.py", "--inside",
    ], check=True)


def check():
    marker = "PRIVATE-NESTED-MARKER"
    path = Path(marker)
    if Path.cwd() != Path("/work") or shutil.disk_usage(".").total != 1048576 or not __debug__:
        raise RuntimeError("Requires the isolated 1 MiB test mount and Python assertions")
    # No host home, provider directories or external network are present.
    # Check access attempts too, including opens that would have failed.
    demo = subprocess.run(["strace", "-f", "-qq", "-e", "trace=file,network",
                           "-o", "/tmp/demo.trace", "/exporter", "demo"],
                          env={"HOME": "/synthetic-home", "PATH": "/usr/bin"},
                          capture_output=True, check=True)
    assert json.loads(demo.stdout)["tokens"] == 33511
    trace = Path("/tmp/demo.trace").read_text()
    assert all(s not in trace for s in ("/synthetic-home", ".claude/", ".codex/",
                                         ".gemini/", "connect(", "socket(AF_INET"))
    print("Demo completed with no provider filesystem lookups or network connections.")
    path.touch(exist_ok=False)
    row = dict(type="assistant", requestId=marker, message=dict(
        id=marker, model=marker, content=[dict(text=marker)], usage=dict(output_tokens=80)))
    process = subprocess.Popen(["/exporter", "serve", "--port", "0", "--claude", marker,
                                "--poll-ms", "50"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        url = process.stdout.readline().decode().strip()
        client = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def wait_for(line):
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                with client.open(url, timeout=1) as response:
                    text = response.read().decode()
                assert marker not in text
                if line in text.splitlines():
                    return text
                time.sleep(0.02)
            raise AssertionError(line)

        up = 'ai_collector_up{agent="claude"} '
        wait_for(up + "1")
        # Fill this disposable filesystem only. Reserve the source row first.
        with path.open("wb") as out:
            out.write(b" " * 1024)
        with open("pressure", "xb") as pressure:
            os.posix_fallocate(pressure.fileno(), 0, shutil.disk_usage(".").free)
        with path.open("r+b") as out:
            out.write((json.dumps(row) + "\n" + marker + "\n").encode())
        assert 'ai_tokens_total{' not in wait_for(up + "0")
        Path("pressure").unlink()
        text = wait_for('ai_tokens_total{agent="claude",model="unknown",type="output"} 80')
        assert up + "1" in text and 'reason="schema"} 1' in text
    finally:
        process.kill()
        stdout, stderr = process.communicate(timeout=3)
        assert marker.encode() not in stdout + stderr
    for file in Path("state").iterdir():
        assert marker.encode() not in file.read_bytes()
    def history(*args, ok=True):
        result = subprocess.run(["/exporter", *args], capture_output=True)
        assert marker.encode() not in result.stderr + result.stdout
        assert (result.returncode == 0) == ok
        return json.loads(result.stdout) if ok else None

    row["timestamp"] = "2025-01-01T00:00:00Z"
    path.write_text(json.dumps(row) + "\n")
    assert history("import", "--claude", marker)["accepted"] == 1
    cut = ["retention", "--before", "2025-01-02", "--apply"]
    with open("pressure", "xb") as pressure:
        os.posix_fallocate(pressure.fileno(), 0, shutil.disk_usage(".").free)
    history(*cut, ok=False)
    Path("pressure").unlink()
    assert history("verify")["tokens"] == 80
    assert history(*cut)["discarded_revisions"] == 1
    assert history("verify")["tokens"] == 0
    assert marker.encode() not in Path("history/ledger.sqlite").read_bytes()
    print("Interrupted retention preserved 80 tokens. Retrying suppressed the event.")
    print("Offline disk pressure and recovery passed. One +80, no marker in scrape, process output or state.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=Path("target/release/agent-usage-exporter"))
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        check()
    else:
        sandbox(args.binary)
