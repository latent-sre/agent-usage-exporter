"""Synthetic history replay alongside the running five-destination check."""
import secrets
import subprocess


def replay(work, history):
    data = work / "pg"
    subprocess.run(["initdb", "-D", data, "--no-locale", "-E", "UTF8", "-U", "trial",
                    "--auth-local=trust", "--auth-host=reject"], check=True, stdout=subprocess.DEVNULL)
    # Keep pg_ctl options constant. The working directory is private and
    # the server resolves the socket path relative to its data directory.
    control = ["pg_ctl", "-D", data, "-w"]
    subprocess.run([*control, "-l", work / "pg.log", "-o",
                    "-c listen_addresses='' -c unix_socket_permissions=0700 -k .", "start"], check=True)
    try:
        for name, value in [("pg.url", "postgresql://trial@localhost:5432/postgres?host=" + str(data)),
                            ("pg.key", secrets.token_hex(32))]:
            path = work / name
            path.touch(mode=0o600, exist_ok=False)
            path.write_text(value)
        for mode in ("direct", "hybrid"):
            remote = ["--postgres-file", "pg.url", "--key-file", "pg.key", "--account", mode,
                      "--installation", "trial"]
            opts = remote if mode == "direct" else [*remote, "--hybrid", "--history-dir", "queue"]
            for expected in (3, 0):
                result = history("import", "--opencode-db", "PRIVATE.db", "--codex", "codex", *opts)
                assert (result["accepted"], result["inherited"]) == (expected, 1)
                assert history("verify", *opts)["tokens"] == 2240
            if mode == "hybrid":
                for expected in (3, 0):
                    assert history("sync", *opts)["acknowledged"] == expected
            assert history("verify", *remote)["tokens"] == 2240
            print(mode, "replayed 2,240 tokens without duplicate credit", flush=True)
    finally:
        subprocess.run([*control, "-m", "fast", "stop"], check=True)
