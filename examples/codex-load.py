"""Compare release binaries or check one build against a SQLite read budget."""
import argparse
import json
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def session(pattern, steps, name="synthetic"):
    yield {"type": "session_meta", "payload": {"id": name}}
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


def measure_append(command, store, trace):
    prefix = ["strace", "-fc", "-e", "trace=pread64", "-o", "calls"] if trace else []
    start = time.monotonic_ns()
    result = subprocess.check_output([*prefix, *command], cwd=store)
    elapsed = (time.monotonic_ns() - start) / 1e6
    summary = json.loads(result)
    assert summary["rows"] == summary["accepted"] == 1
    if not trace:
        return elapsed
    lines = Path(store, "calls").read_text().splitlines()
    for line in lines:
        if line.rstrip().endswith("pread64"):
            return int(line.split()[3])
    raise RuntimeError("strace did not report pread64 calls")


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
            if i == rounds:
                calls = measure_append(command, tmp, True)
            else:
                times.append(measure_append(command, tmp, False))
        verified = json.loads(subprocess.check_output([binary, "verify"], cwd=tmp))
        end = steps + rounds + 1
        expected = 20 * end - (5 if pattern == "mixed" and end % 4 >= 2 else 0)
        assert verified["tokens"] == expected and verified["conflicts"] == 0
        print(pattern, steps, "increments, median ms", round(statistics.median(times), 2),
              "pread64 calls", calls, "verified", expected, flush=True)


def multi_source(binaries, steps, rounds, pattern):
    """Alternate two independent sessions and make an unrelated write in the same scope."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        order = list(range(len(binaries)))
        stores = [root / f"history-{i}" for i in order]
        stores[0].mkdir()
        sources = [root / "a.jsonl", root / "b.jsonl"]
        streams = []
        for source in sources:
            rows = (json.dumps(row, separators=(",", ":")) + "\n"
                    for row in session(pattern, steps + rounds + 3, source.stem))
            source.write_text("".join(next(rows) for _ in range(steps + 2)))
            streams.append(rows)
            result = subprocess.check_output(
                [binaries[0], "import", "--codex", source], cwd=stores[0])
            assert json.loads(result)["accepted"] == steps
        # Same initial history, sources, page layout and checkpoints for each build.
        for store in stores[1:]:
            shutil.copytree(stores[0], store)

        def advance(index, trace=False):
            source = sources[index]
            with source.open("a") as out:
                out.write(next(streams[index]))
            costs = [None] * len(stores)
            for i in order:
                costs[i] = measure_append([binaries[i], "import", "--codex", source], stores[i], trace)
            return costs

        # Prime both sessions, then time only alternating appends. Trace
        # separate processes so tracing overhead never enters the medians.
        advance(0)
        advance(1)
        samples = []
        for _ in range(rounds):
            samples.extend(advance(i) for i in (0, 1))
            order.reverse()
        same = advance(1, trace=True)
        switched = advance(0, trace=True)
        claude = root / "claude"
        claude.write_text(json.dumps(dict(type="assistant", requestId="example",
                                          message=dict(id="one", usage=dict(output_tokens=80)))) + "\n")
        for binary, store in zip(binaries, stores, strict=True):
            result = subprocess.check_output([binary, "import", "--claude", claude], cwd=store)
            assert json.loads(result)["accepted"] == 1
        after_claude = advance(0, trace=True)
        expected = (2 * (steps + rounds) + 5) * 20 + 80
        for i, (binary, store) in enumerate(zip(binaries, stores, strict=True)):
            verified = json.loads(subprocess.check_output([binary, "verify"], cwd=store))
            assert verified["tokens"] == expected and verified["conflicts"] == 0
            idle = subprocess.check_output([binary, "import", "--codex-root", root], cwd=store)
            assert json.loads(idle)["rows"] == 0
            elapsed = statistics.median(pair[i] for pair in samples)
            label = ("before", "after")[i] if len(binaries) == 2 else "check"
            print(pattern, steps, label, "alternating median ms", round(elapsed, 2),
                  "pread64 same / switch / after Claude", same[i], switched[i], after_claude[i],
                  "verified", expected, flush=True)
        return list(zip(same, switched, after_claude, strict=True))


def check_reads(binary, rounds):
    # A healthy append used about 50 reads in qualification. Allow for page
    # layout and startup variation, while catching a rescan of either session.
    limit = 256
    failures = []
    for pattern in ("output", "steady", "once"):
        counts, = multi_source([binary], 4096, rounds, pattern)
        for phase, calls in zip(("same session", "session switch", "after Claude"), counts, strict=True):
            if not 0 < calls <= limit:
                failures.append(f"{pattern}, {phase} used {calls} pread64 calls (expected 1–{limit})")
    if failures:
        raise SystemExit("\n".join(failures))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path, help="baseline executable or the build to check")
    parser.add_argument("after", type=Path, nargs="?", help="second executable for comparisons")
    parser.add_argument("--rounds", type=int, default=6)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check-reads", action="store_true",
                      help="check one executable with two 4,096-increment sessions (Linux strace)")
    mode.add_argument("--multi-source", type=int, metavar="STEPS",
                      help="alternate two sessions with STEPS initial increments per session (Linux strace)")
    mode.add_argument("--incremental", action="store_true",
                      help="time single-row imports and count positional reads with Linux strace")
    args = parser.parse_args()
    if not __debug__:
        parser.error("the accounting checks require Python assertions")
    if args.rounds < 1:
        parser.error("at least one round is required")
    if args.check_reads:
        if args.after is not None:
            parser.error("--check-reads takes a single executable")
        check_reads(args.before.resolve(), args.rounds)
        raise SystemExit(0)
    if args.after is None:
        parser.error("comparison requires two executables")
    binaries = [args.before.resolve(), args.after.resolve()]
    if args.multi_source is not None:
        if args.multi_source < 3:
            parser.error("multi-source needs at least three initial increments")
        for pattern in ("output", "steady", "once"):
            multi_source(binaries, args.multi_source, args.rounds, pattern)
        raise SystemExit(0)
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
