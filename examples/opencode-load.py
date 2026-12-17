"""Linux, synthetic OpenCode load and outage trial. Run with an isolated network."""
import json
from typing import NamedTuple
import opencode_fixture as fixture
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.request import build_opener, ProxyHandler

client = build_opener(ProxyHandler({}))


class Resources(NamedTuple):
    ticks: int
    reads: int
    peak_kib: int


def trial(binary, root):
    directory = root / "source"
    directory.mkdir()
    source = directory / "fixture.db"
    db = sqlite3.connect(source)
    db.executescript(fixture.SCHEMA)

    def batch(start, size, settled):
        now = time.time_ns() // 1_000_000
        data = json.dumps(fixture.message(now, now if settled else None, copies=300))
        db.executemany(fixture.INSERT, ((str(i), "other", i, now, now, data)
                                       for i in range(start, start + size)))
        db.commit()

    def wait(url, sample):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            with client.open(url, timeout=3) as response:
                body = response.read().decode()
            assert "PRIVATE" not in body
            if sample in body.splitlines():
                return
            time.sleep(0.01)
        raise RuntimeError("Missing synthetic sample " + sample)

    def resource(proc):
        path = Path("/proc") / str(proc.pid)
        fields = (path / "stat").read_text().split()
        ticks = sum(map(int, fields[13:15]))
        reads = int((path / "io").read_text().split()[1])
        peak = int((path / "status").read_text().split("VmHWM:")[1].split()[0])
        return Resources(ticks, reads, peak)

    batch(0, 4096, True)
    boot = time.monotonic()
    with subprocess.Popen([binary, "serve", "--opencode-db", "source/fixture.db", "--poll-ms", "50",
                           "--port", "0"], cwd=root, stdout=subprocess.PIPE, text=True) as proc:
        try:
            url = proc.stdout.readline().strip()
            up = 'ai_collector_up{agent="opencode"} '
            output = 'ai_tokens_total{agent="opencode",model="gpt-5",type="output"} '
            wait(url, up + "1")
            wait(url, output + "0")
            print("Startup (s)", round(time.monotonic() - boot, 3))
            before = resource(proc)
            idle = time.monotonic()
            time.sleep(5)
            after = resource(proc)
            print("Idle ticks", after.ticks - before.ticks, "percent of one core", round(100 * (after.ticks - before.ticks) / os.sysconf("SC_CLK_TCK")
                                               / (time.monotonic() - idle), 3),
                  "idle read characters", after.reads - before.reads)
            # More than the 512-entry pending set. The fallback must revisit
            # the overflow even if every row keeps the same primary key.
            batch(4096, 600, False)
            # SQLite assigns the sentinel a rowid after every pending row.
            # Only complete them once this distinct input reaches the scrape.
            now = time.time_ns() // 1_000_000
            sentinel = fixture.message(now, now, route="openrouter")
            sentinel["tokens"] = dict(input=1, output=0, reasoning=0, cache=dict(read=0, write=0))
            db.execute(fixture.INSERT, ("sentinel", "other", 4696, now, now, json.dumps(sentinel)))
            db.commit()
            wait(url, 'ai_provider_tokens_total{agent="opencode",model="gpt-5",'
                      'provider="openrouter",type="input"} 1')
            wait(url, output + "0")
            completed = time.time_ns() // 1_000_000
            db.execute("UPDATE session_message SET data=json_set(data,'$.time.completed',?), "
                       "time_updated=? WHERE seq>=4096 AND seq<4696", (completed, completed))
            db.commit()
            commit = time.monotonic()
            wait(url, output + "30000")
            print("600 completions (s)", round(time.monotonic() - commit, 3))
            # Keep SQLite's main file and both sidecars together. An
            # existing writer can still commit using the open descriptors.
            directory.rename(root / "away")
            wait(url, up + "0")
            batch(4697, 1, True)
            wait(url, output + "30000")
            (root / "away").rename(directory)
            wait(url, up + "1")
            wait(url, output + "30050")
            batch(4698, 1, True)
            wait(url, output + "30100")
            print("Outage recovered once. Peak KiB", resource(proc).peak_kib)
        finally:
            try:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
            finally:
                db.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        trial(Path(sys.argv[1]).resolve(), Path(tmp))
