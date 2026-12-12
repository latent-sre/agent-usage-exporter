"""Run Linux-only synthetic Claude scans or summarize the archived JSONL."""

import argparse
import itertools
import json
import subprocess
import sys
import tempfile
import time
from collections import defaultdict
from pathlib import Path
from statistics import median

READERS = ("native", "file", "tok", "vct")
RECORD_SIZE = 16 * 1024


def row(index, session, tokens=80):
    record = {
        "type": "assistant",
        "sessionId": session,
        "timestamp": "2026-01-01T00:00:00Z",
        "requestId": f"r{index}",
        "uuid": f"entry-{session}-{index}-{tokens}",
        "message": {
            "id": f"m{index}",
            "type": "message",
            "role": "assistant",
            "model": "claude-sonnet-4-6",
            "usage": {"input_tokens": 100, "output_tokens": tokens},
            "content": [{"type": "text", "text": "pad"}],
        },
    }
    raw = json.dumps(record, separators=(",", ":")).encode() + b"\n"
    return raw.replace(
        b'"pad"',
        b'"' + b"PRIVATE_SENTINEL".ljust(RECORD_SIZE - len(raw) + 3, b"x") + b'"',
    )


def workload(directory, files, rows):
    """Each yield supplies a phase and an independently expected cumulative total."""
    for i in range(files):
        with (directory / f"session{i}.jsonl").open("wb") as out:
            for j in range(rows):
                out.write(row(i * rows + j, f"session{i}"))
    count = files * rows
    total = count * 80
    yield "first", total
    for _ in range(3):
        yield "repeat", total

    def append(data):
        with (directory / "session0.jsonl").open("ab") as out:
            out.write(data)

    for index in range(count, count + 3):
        append(row(index, "session0"))
        total += 80
        yield "append", total
    append(row(count + 2, "session0"))
    yield "same_file_repeat", total
    (directory / "other.jsonl").write_bytes(row(count + 2, "other"))
    yield "cross_file_copy", total
    append(row(count + 2, "session0", 90))
    yield "updated", total + 10


def io(pid):
    proc = Path("/proc") / str(pid)
    reads = int((proc / "io").read_text().splitlines()[0].split()[1])
    peak = int((proc / "status").read_text().split("VmHWM:")[1].split()[0])
    return reads, peak


def measure(name, files, rows):
    home = Path("/data/fixture")
    directory = home / ".claude/projects/demo"
    directory.mkdir(parents=True)
    env = {
        "HOME": str(home),
        "PATH": "/usr/bin",
        "RAYON_NUM_THREADS": "2",
        "VCT_NO_NETWORK": "1",
        "TZ": "UTC",
    }
    steps = workload(directory, files, rows)
    first = next(steps)
    with subprocess.Popen(
        ["/reader"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        env=env,
        cwd=home,
        text=True,
    ) as proc:
        try:
            for phase, expected in itertools.chain([first], steps):
                before, _ = io(proc.pid)
                start = time.perf_counter_ns()
                proc.stdin.write("next\n")
                proc.stdin.flush()
                total, micros = map(int, proc.stdout.readline().split())
                elapsed = (time.perf_counter_ns() - start) / 1e6
                after, peak = io(proc.pid)
                print(
                    json.dumps(
                        {
                            "parser": name,
                            "phase": phase,
                            "expected": expected,
                            "total": total,
                            "ms": round(elapsed, 3),
                            "inner_ms": micros / 1000,
                            "read": after - before,
                            "peak_kib": peak,
                        }
                    ),
                    flush=True,
                )
            proc.stdin.close()
            if proc.wait(timeout=12):
                raise RuntimeError(f"{name} reader failed")
        finally:
            if proc.poll() is None:
                proc.kill()


def launch(target, name, files, rows):
    binary = target / "release/examples" / f"bench-{name}"
    with tempfile.TemporaryDirectory() as scratch:
        cmd = [
            "bwrap",
            "--die-with-parent",
            "--unshare-net",
            "--unshare-pid",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--symlink",
            "usr/bin",
            "/bin",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
            str(binary.resolve()),
            "/reader",
            "--ro-bind",
            str(Path(__file__).resolve()),
            "/compare.py",
            "--bind",
            scratch,
            "/data",
            "--chdir",
            "/data",
            "--clearenv",
            "/usr/bin/python3",
            "/compare.py",
            "--inside",
            name,
            str(files),
            str(rows),
        ]
        subprocess.run(cmd, check=True, timeout=180)


def summary(paths):
    groups = defaultdict(list)
    for path in paths:
        for line in path.read_text().splitlines():
            r = json.loads(line)
            groups[r["parser"]].append(r)
    for name in READERS:
        rows = groups[name]
        if not rows or len(rows) % 10:
            raise ValueError(f"Incomplete measurements for {name}")
        times = []
        for phase in ("first", "repeat", "append"):
            samples = [r["ms"] for r in rows if r["phase"] == phase]
            times.append(round(median(samples), 3))
        errors = [
            (r["phase"], r["total"] - r["expected"])
            for r in rows
            if r["total"] != r["expected"]
        ]
        peak = max(r["peak_kib"] for r in rows) / 1024
        reads = median(r["read"] for r in rows if r["phase"] == "append")
        print(
            f"{name}: first/repeat/append ms={times} peak={peak:.2f} MiB append rchar={reads} errors={errors}"
        )


if __name__ == "__main__":
    if sys.argv[1:2] == ["--inside"]:
        measure(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        mode = parser.add_mutually_exclusive_group(required=True)
        mode.add_argument("--summary", type=Path, nargs="+")
        mode.add_argument("--target", type=Path, help="Shared Cargo target directory")
        parser.add_argument(
            "--full", action="store_true", help="2 GiB per reader, three rounds"
        )
        args = parser.parse_args()
        if args.summary:
            summary(args.summary)
        else:
            for i in range(3 if args.full else 1):
                for name in READERS[i:] + READERS[:i]:
                    launch(
                        args.target,
                        name,
                        64 if args.full else 2,
                        2048 if args.full else 12,
                    )
