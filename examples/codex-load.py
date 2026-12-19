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
        # Each group of four steps adds 60 input and 20 output. The mixed
        # stream has flat output every other step, shifting the guard key.
        counts = dict(input_tokens=15 * n, output_tokens=5 * n)
        if pattern == "total":
            counts = dict(total_tokens=20 * n)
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--rounds", type=int, default=6)
    args = parser.parse_args()
    binaries = [args.before.resolve(), args.after.resolve()]
    for pattern, steps in [("detailed", 4096), ("sparse", 4096), ("total", 4096), ("mixed", 1200)]:
        rows = (json.dumps(row, separators=(",", ":")) + "\n" for row in session(pattern, steps))
        fixture = "".join(rows).encode()
        times = [[], []]
        for run in range(args.rounds):
            for i in (run % 2, 1 - run % 2):
                times[i].append(measure(binaries[i], fixture, steps))
        for label, results in zip(["before", "after"], times, strict=True):
            medians = [round(statistics.median(col), 1) for col in zip(*results, strict=True)]
            print(pattern, steps, label, "median ms (import, verify, idle)", medians, flush=True)
