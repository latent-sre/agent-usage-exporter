"""Compare two release binaries against identical disposable Codex sessions."""
import argparse
import json
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def session(pattern, steps):
    yield {"type": "session_meta", "payload": {"id": "synthetic"}}
    for n in range(steps + 1):
        # Every group of four adds 80. The mixed stream has flat output
        # every other step, changing which counter orders the interval.
        counts = dict(input_tokens=15 * n, output_tokens=5 * n)
        if pattern == "total":
            counts = dict(total_tokens=20 * n)
        elif pattern == "output":
            counts = dict(total_tokens=20 * n, output_tokens=20 * n)
        elif pattern in ("steady", "once"):
            # Identical endpoints after step three. Only "once" needs an
            # input reservation while output is flat at the second step.
            if pattern == "once" and n == 2:
                counts["output_tokens"] -= 5
        elif pattern == "mixed":
            if n % 4 >= 2:
                counts["output_tokens"] -= 5
        else:
            counts["total_tokens"] = 20 * n
            if pattern == "detailed":
                counts.update(cached_input_tokens=4 * n, reasoning_output_tokens=2 * n,
                              cache_write_input_tokens=0)
            elif n % 2 == 0:
                del counts["input_tokens"]
        yield {"type": "event_msg", "payload": {"type": "token_count",
               "info": {"total_token_usage": counts}}}


def measure(binary, fixture, steps):
    with tempfile.TemporaryDirectory() as tmp:
        Path(tmp, "session").write_bytes(fixture)

        def timed(*args):
            start = time.monotonic_ns()
            result = subprocess.check_output([binary, *args], cwd=tmp)
            return json.loads(result), (time.monotonic_ns() - start) / 1e6

        imported, initial = timed("import", "--codex", "session")
        verified, verification = timed("verify")
        replay, idle = timed("import", "--codex", "session")
        assert imported["accepted"] == steps and verified["tokens"] == steps * 20
        assert verified["conflicts"] == 0 and replay["rows"] == 0
        return initial, verification, idle


def incremental(binary, steps, rounds, pattern):
    """Time fresh processes and trace one separate append without recording payloads."""
    rows = (json.dumps(row, separators=(",", ":")) + "\n"
            for row in session(pattern, steps + rounds + 1))
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp, "session")
        source.write_text("".join(next(rows) for _ in range(steps + 2)))
        command = [binary, "import", "--codex", "session"]
        imported = json.loads(subprocess.check_output(command, cwd=tmp))
        assert imported["accepted"] == steps
        times = []
        for i in range(rounds + 1):
            with source.open("a") as out:
                out.write(next(rows))
            trace = ["strace", "-fc", "-e", "trace=pread64", "-o", "calls"] if i == rounds else []
            start = time.monotonic_ns()
            result = subprocess.check_output([*trace, *command], cwd=tmp)
            elapsed = (time.monotonic_ns() - start) / 1e6
            assert json.loads(result)["accepted"] == 1
            if not trace:
                times.append(elapsed)
        trace = Path(tmp, "calls").read_text().splitlines()
        calls = next(line.split()[3] for line in trace if line.endswith("pread64"))
        verified = json.loads(subprocess.check_output([binary, "verify"], cwd=tmp))
        end = steps + rounds + 1
        expected = 20 * end - (5 if pattern == "mixed" and end % 4 >= 2 else 0)
        assert verified["tokens"] == expected and verified["conflicts"] == 0
        print(pattern, steps, "increments, median ms", round(statistics.median(times), 2),
              "pread64 calls", calls, "verified", expected, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--rounds", type=int, default=6)
    parser.add_argument("--incremental", action="store_true",
                        help="time single-row imports and count positional reads with Linux strace")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("at least one round is required")
    binaries = [args.before.resolve(), args.after.resolve()]
    if args.incremental:
        for steps in [1024, 4096, 16384]:
            for pattern in ("output", "steady", "once", "mixed"):
                for label, binary in zip(["before", "after"], binaries, strict=True):
                    print(label, end=" ")
                    incremental(binary, steps, args.rounds, pattern)
        raise SystemExit(0)
    workloads = [("detailed", 4096), ("sparse", 4096), ("total", 4096), ("output", 4096), ("mixed", 1200)]
    for pattern, steps in workloads:
        rows = (json.dumps(row, separators=(",", ":")) + "\n" for row in session(pattern, steps))
        fixture = "".join(rows).encode()
        times = [[], []]
        for run in range(args.rounds):
            for i in (run % 2, 1 - run % 2):
                times[i].append(measure(binaries[i], fixture, steps))
        for label, results in zip(["before", "after"], times, strict=True):
            medians = [round(statistics.median(col), 1) for col in zip(*results, strict=True)]
            print(pattern, steps, label, "median ms (import, verify, idle)", medians, flush=True)
