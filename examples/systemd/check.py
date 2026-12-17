"""Exercise boot wiring, scan costs and source recovery without a host service."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time


UNIT = "ai-exporter-watch@.service"
INSTANCE = "ai-exporter-watch@demo.service"
HOME = Path("/home/demo")
CONFIG = HOME / ".config/ai-exporter"
STATE = HOME / ".local/state/ai-exporter"
ROOT = HOME / ".claude/projects"
APP = "/usr/local/bin/ai-exporter"
PREVIOUS = "/previous"
EMULATOR = "/emulator"
OUTPUT = 'ai_tokens_total{agent="claude",model="demo",type="output"} '
READER = 'ai_collector_up{agent="claude"} '


def sandbox(binary, seconds, previous, emulator):
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        for name in ("state", "config", "projects"):
            (work / name).mkdir(mode=0o700)
        (work / "state" / STATE.name).mkdir(mode=0o700)
        (work / "config/scrape.token").write_text(secrets.token_hex(32))
        (work / "config/exporter.toml").write_text(f'''version = 1
port = 0
poll_ms = 1000
scrape_token_file = "scrape.token"
state_dir = "{STATE}"
''')
        for i in range(375):
            (work / "projects" / f"{i}.jsonl").write_text(row(i))
        (work / "roots.conf").write_text(f"[Service]\nBindReadOnlyPaths={ROOT}\n")
        # Host home, credentials, networking and systemd manager are absent.
        subprocess.run([
            "bwrap", "--unshare-all", "--die-with-parent", "--clearenv",
            "--setenv", "HOME", str(HOME),
            "--setenv", "PATH", "/usr/bin", "--ro-bind", "/usr", "/usr",
            "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib",
            "--symlink", "usr/lib64", "/lib64", "--dev", "/dev", "--proc", "/proc",
            "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/usr/local",
            "--ro-bind", binary.resolve(), APP, "--ro-bind", Path(__file__).resolve(), "/check.py",
            *(["--ro-bind", previous.resolve(), PREVIOUS] if previous else []),
            *(["--ro-bind", emulator.resolve(), EMULATOR] if emulator else []),
            "--ro-bind", Path(__file__).with_name(UNIT).resolve(), f"/etc/systemd/system/{UNIT}",
            "--ro-bind", work / "roots.conf", f"/etc/systemd/system/{INSTANCE}.d/roots.conf",
            "--bind", work / "config", "/setup", "--ro-bind", work / "config", CONFIG,
            "--bind", work / "state", STATE.parent,
            "--ro-bind", work / "projects", ROOT, "--bind", work / "projects", "/producer",
            "/usr/bin/python3", "/check.py", "--inside", "--offline-seconds", str(seconds),
            *(["--upgrade-from", PREVIOUS] if previous else []),
            *(["--emulator", EMULATOR] if emulator else []),
        ], check=True)


def row(index):
    return json.dumps(dict(type="assistant", requestId=str(index),
                           timestamp=datetime.now(timezone.utc).isoformat(),
                           message=dict(id=str(index), model="demo", usage=dict(output_tokens=80)))) + "\n"


def unit_check():
    unit = Path("/etc/systemd/system") / UNIT
    subprocess.run(["systemd-analyze", "verify", "--man=no", INSTANCE], check=True)
    with tempfile.TemporaryDirectory() as folder:
        units = Path(folder, "etc/systemd/system")
        units.mkdir(parents=True)
        shutil.copy(unit, units)
        shutil.copy("/usr/lib/systemd/system/multi-user.target", units)
        link = units / "multi-user.target.wants" / INSTANCE
        for operation in ["enable", "disable"]:
            subprocess.run(["systemctl", "--quiet", "--root", folder, operation, INSTANCE], check=True)
            assert link.is_symlink() == (operation == "enable")
    print("Unit syntax and temporary boot-target links passed.", flush=True)


def usage(pid):
    proc = Path(f"/proc/{pid}")
    times = (proc / "stat").read_text().split()
    io = dict(line.split(": ") for line in (proc / "io").read_text().splitlines())
    return (time.monotonic(), (int(times[13]) + int(times[14])) / os.sysconf("SC_CLK_TCK"),
            int(io["rchar"]), int(io["wchar"]))


def measure(pid, label, start):
    elapsed, cpu, reads, writes = [a-b for a, b in zip(usage(pid), start, strict=True)]
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    peak = next(int(line.split()[1]) for line in status if line.startswith("VmHWM:"))
    print(f"{label} {elapsed:.2f} s, {100*cpu/elapsed:.2f}% of one CPU, {peak} KiB peak RSS, "
          f"{reads} bytes read, {writes} bytes written (system calls)", flush=True)


@contextmanager
def serve(binary, recovered=None):
    proc = subprocess.Popen([*binary, "serve", "--config", CONFIG / "exporter.toml"],
                            stdout=subprocess.PIPE, text=True)
    try:
        url = proc.stdout.readline().strip()
        assert url.startswith("http://127.0.0.1:") and url.endswith("/metrics")
        port = int(url.split(":")[-1].split("/")[0])
        headers = {"Authorization": "Bearer " + (CONFIG / "scrape.token").read_text()}

        def get(path, expected=200, auth=False):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
            try:
                conn.request("GET", path, headers=headers if auth else {})
                response = conn.getresponse()
                assert response.status == expected, (path, response.status)
                return response.read().decode().splitlines()
            finally:
                conn.close()

        def wait(ready, amount):
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                lines = get("/metrics", auth=True)
                totals = [int(line.split()[-1]) for line in lines if line.startswith(OUTPUT)]
                if (READER + str(int(ready)) in lines and totals == [amount]
                        and 'ai_collector_files_tracked{agent="claude"} 375' in lines
                        and (recovered is None or
                             f'ai_recovered_tokens_total{{agent="claude"}} {recovered}' in lines)):
                    get("/healthz")
                    get("/readyz", 200 if ready else 503)
                    return
                time.sleep(0.1)
            raise RuntimeError(f"Failed to reach ready={ready}, output={amount}, recovered={recovered}")

        get("/metrics", 401)
        wait(True, 0)
        yield proc, wait
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
        proc.stdout.close()


def cli(binary, *args):
    result = subprocess.run([*binary, *args], cwd="/setup", text=True,
                            capture_output=True, timeout=15, check=True)
    assert str(HOME) not in result.stdout + result.stderr
    return result.stdout


def start_and_interrupt(binary, config, source, seconds):
    report = cli(binary, "discover", "--defaults")
    assert "claude status=found files=375" in report and report.count("status=missing") == 2
    original = config.read_bytes()
    cli(binary, "configure", "claude", "--watch")
    assert config.read_bytes() == original
    cli(binary, "configure", "claude", "--watch", "--apply")
    assert "claude root readable=true files=375" in cli(binary, "doctor")
    producer = source.parent
    with serve(binary) as (proc, wait):
        start = usage(proc.pid)
        time.sleep(5)
        measure(proc.pid, "Idle", start)
        with source.open("a") as out:
            producer.chmod(0)
            try:
                wait(False, 0)
                value = row("outage")
                out.write(value * 2)
                out.flush()
                start = usage(proc.pid)
                time.sleep(seconds)
                wait(False, 0)
                measure(proc.pid, "Unavailable", start)
            finally:
                producer.chmod(0o700)
        wait(True, 80)
        proc.kill()
        proc.wait(timeout=5)


def resume_and_append(binary, source, recovered=None):
    with source.open("a") as out:
        out.write(row("offline"))
    with serve(binary, recovered=recovered) as (proc, wait):
        start = usage(proc.pid)
        with source.open("a") as out:
            out.writelines(row(1000 + i) for i in range(256))
        wait(True, 256 * 80)
        measure(proc.pid, "Burst", start)


def upgrade_and_restore(previous, candidate, config, source):
    # Copy all sidecars after the forced exit. Keep the watched file at the same inode.
    snapshot = STATE.with_name("before-upgrade")
    shutil.copytree(STATE, snapshot)
    installed = config.read_bytes()
    assert "claude root readable=true files=375" in cli(candidate, "doctor")
    resume_and_append(candidate, source, recovered=80)
    assert config.read_bytes() == installed
    STATE.rename(STATE.with_name("after-upgrade"))
    snapshot.rename(STATE)
    # The old checkpoint predates both the offline row and burst.
    with serve(previous, recovered=(1 + 256) * 80) as (_, wait):
        with source.open("a") as out:
            out.write(row("after-rollback") * 2)
        wait(True, 80)
    print("Upgrade recovered 80. Rollback recovered 20560 with zero live, then +80 once.")


def exercise(seconds, previous, emulator):
    producer = Path("/producer")
    assert Path(__file__) == Path("/check.py") and os.getuid() != 0
    assert os.statvfs(ROOT).f_flag & os.ST_RDONLY and producer.samefile(ROOT)
    unit_check()
    # The operator edits through /setup. The service sees the same config read-only.
    config = CONFIG / "exporter.toml"
    assert os.statvfs(CONFIG).f_flag & os.ST_RDONLY
    original = config.read_bytes()
    source = producer / "0.jsonl"
    prefix = [EMULATOR] if emulator else []
    candidate = [*prefix, APP]
    previous_binary = [*prefix, PREVIOUS] if previous else candidate
    if previous:
        old, new = (cli(binary, "--version").strip() for binary in (previous_binary, candidate))
        if old == new:
            raise RuntimeError("Choose two different exporter versions for the upgrade check")
        print(f"Testing {old} to {new}", flush=True)
    start_and_interrupt(previous_binary, config, source, seconds)
    if previous:
        upgrade_and_restore(previous_binary, candidate, config, source)
    else:
        resume_and_append(candidate, source)
    cli(previous_binary, "configure", "claude", "--rollback", "--apply")
    assert config.read_bytes() == original
    print("Read-only discovery, preview, source recovery +80 once, restart baseline 0, "
          "new burst +20480 and exact config rollback passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=Path("target/release/agent-usage-exporter"))
    parser.add_argument("--upgrade-from", type=Path,
                        help="previous verified binary for a stopped checkpoint upgrade and rollback")
    parser.add_argument("--emulator", type=Path,
                        help="static user-mode emulator for both verified binaries")
    parser.add_argument("--offline-seconds", type=int, default=5)
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not __debug__ or args.offline_seconds < 1:
        parser.error("Enable assertions and choose a positive outage duration")
    os.umask(0o077)
    if args.inside:
        exercise(args.offline_seconds, args.upgrade_from, args.emulator)
    else:
        sandbox(args.binary, args.offline_seconds, args.upgrade_from, args.emulator)
