"""Linux, synthetic OpenCode load and outage trial. Run with an isolated network."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.request import build_opener, ProxyHandler

client = build_opener(ProxyHandler({}))


def trial(binary, root):
    source = root / "fixture.db"
    db = sqlite3.connect(source)
    db.executescript("""
      PRAGMA journal_mode=WAL;
      CREATE TABLE session_v2(id TEXT PRIMARY KEY,time_created INTEGER,fork_session_id TEXT);
      CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,
        time_created INTEGER,data TEXT);
      INSERT INTO session_v2 VALUES ('root',1000,NULL);
    """)

    def batch(start, size, settled):
        now = time.time_ns() // 1_000_000
        data = json.dumps(dict(time=dict(completed=now if settled else None),
                               content="PRIVATE" * 300, model=dict(id="gpt-5", providerID="openai"),
                               tokens=dict(input=400, output=50, reasoning=30,
                                           cache=dict(read=600, write=0))))
        db.executemany("INSERT INTO session_message VALUES (?, 'root', 'assistant', ?, ?)",
                       ((str(i), now, data) for i in range(start, start + size)))
        db.commit()

    def wait(sample):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            with client.open(url, timeout=3) as response:
                body = response.read().decode()
            assert "PRIVATE" not in body
            if sample in body.splitlines():
                return
            time.sleep(0.01)
        raise RuntimeError("Missing synthetic sample " + sample)

    def resource():
        path = Path("/proc") / str(proc.pid)
        fields = (path / "stat").read_text().split()
        ticks = sum(map(int, fields[13:15]))
        reads = int((path / "io").read_text().split()[1])
        peak = int((path / "status").read_text().split("VmHWM:")[1].split()[0])
        return ticks, reads, peak

    batch(0, 4096, True)
    start = time.monotonic()
    with subprocess.Popen([binary, "serve", "--opencode-db", "fixture.db", "--poll-ms", "50",
                           "--port", "0"], cwd=root, stdout=subprocess.PIPE, text=True) as proc:
        try:
            url = proc.stdout.readline().strip()
            up = 'ai_collector_up{agent="opencode"} '
            output = 'ai_tokens_total{agent="opencode",model="gpt-5",type="output"} '
            wait(up + "1")
            wait(output + "0")
            print("Startup (s)", round(time.monotonic() - start, 3))
            before = resource()
            start = time.monotonic()
            time.sleep(5)
            after = resource()
            print("Idle ticks", after[0] - before[0], "percent of one core", round(100 * (after[0] - before[0]) / os.sysconf("SC_CLK_TCK")
                                               / (time.monotonic() - start), 3),
                  "idle read characters", after[1] - before[1])
            # More than the 512-entry pending set. The fallback must revisit
            # the overflow even if every row keeps the same primary key.
            batch(4096, 600, False)
            time.sleep(1.5)
            wait(output + "0")
            db.execute("UPDATE session_message SET data=json_set(data,'$.time.completed',?) "
                       "WHERE CAST(id AS integer)>=4096", (time.time_ns() // 1_000_000,))
            db.commit()
            start = time.monotonic()
            wait(output + "30000")
            print("600 completions (s)", round(time.monotonic() - start, 3))
            db.close()
            source.rename(root / "away")
            wait(up + "0")
            (root / "away").rename(source)
            wait(up + "1")
            wait(output + "30000")
            db = sqlite3.connect(source)
            batch(4696, 1, True)
            wait(output + "30050")
            print("Outage recovered once. Peak KiB", resource()[2])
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
