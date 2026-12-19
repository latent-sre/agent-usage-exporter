"""Compare two Linux release builds on synthetic file appends and an idle partial row."""
import argparse
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import time
from urllib.request import build_opener, ProxyHandler

CLIENT = build_opener(ProxyHandler({}))
EVENT = (b'{"type":"assistant","requestId":"r","message":{"id":"m","model":"demo",'
         b'"usage":{"output_tokens":80}}}\n')
UP = 'ai_collector_up{agent="claude"} 1'
OUTPUT = 'ai_tokens_total{agent="claude",model="demo",type="output"} 80'


def wait(url, *samples):
    until = time.monotonic() + 30
    longest = 0
    while time.monotonic() < until:
        start = time.monotonic()
        with CLIENT.open(url, timeout=3) as response:
            lines = response.read().decode().splitlines()
        longest = max(longest, time.monotonic() - start)
        if all(sample in lines for sample in samples):
            return longest
        time.sleep(0.01)
    raise RuntimeError("Expected synthetic samples did not arrive")


def trial(binary, rows, measure_idle):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "source"
        path.touch()
        cmd = [binary, "serve", "--claude", "source", "--poll-ms", "50", "--port", "0"]
        with subprocess.Popen(cmd, cwd=directory, stdout=subprocess.PIPE, text=True) as proc:
            try:
                url = proc.stdout.readline().strip()
                status = Path("/proc") / str(proc.pid)

                def reads():
                    return int((status / "io").read_text().split("rchar:")[1].split()[0])

                def ticks():
                    return sum(map(int, (status / "stat").read_text().split()[13:15]))

                wait(url, UP)
                before = reads()
                start = time.monotonic()
                path.write_bytes(rows)
                longest = wait(url, UP, OUTPUT, 'ai_collector_duplicates_suppressed_total{agent="claude"} 1')
                elapsed = time.monotonic() - start
                read = reads() - before
                peak = int((status / "status").read_text().split("VmHWM:")[1].split()[0])
                if measure_idle:
                    with path.open("ab") as out:
                        out.write(b" " * (1024 * 1024))
                    time.sleep(0.5)
                    before, cpu = reads(), ticks()
                    time.sleep(5)
                    print(binary.name, "5 s idle with partial line, ticks and rchar", ticks() - cpu, reads() - before)
                    wait(url, UP, OUTPUT)
                return read, elapsed * 1000, longest * 1000, peak
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("builds", type=Path, nargs=2, metavar="BINARY")
    args = parser.parse_args()
    builds = [path.resolve(strict=True) for path in args.builds]
    for size, count in [(32, 131072), (256, 32768), (16384, 2048)]:
        records = (b'{"type":"user"}'.ljust(size - 1) + b"\n") * count + EVENT * 2
        runs = [[], []]
        for pair in range(6):
            for index in ((0, 1) if pair % 2 == 0 else (1, 0)):
                runs[index].append(trial(builds[index], records, pair == 0 and size == 32))
        print(count, "rows of", size, "bytes plus repeated 80. Median rchar, ms, slowest scrape ms, peak KiB")
        for index, samples in enumerate(runs):
            print(index + 1, builds[index].name, *(round(median(x), 2) for x in zip(*samples)), flush=True)
