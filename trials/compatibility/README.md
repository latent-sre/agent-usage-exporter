# Rust dependency compatibility trial

An unpublished test package sharing [wire assertions](../common/mod.rs) with the [parser comparison](../parser-comparison/README.md) for the [first export path](../../docs/telemetry.md). The [manifest](Cargo.toml) and lockfile describe a candidate graph. They do not commit the shipping executable to every dependency.

## Reproduce

Use a clean shell with no provider, proxy or OpenTelemetry overrides. Run as an ordinary user on Linux with rustup and a C/C++ build toolchain. The [repository toolchain](../../rust-toolchain.toml) pins stable Rust with rustfmt and Clippy. Cargo needs the registry on the first fetch. Tests use fabricated records, temporary files and ephemeral loopback ports.

```sh
cd trials/compatibility
cargo fetch --locked
cargo fmt --check
cargo test --frozen
cargo test --frozen --features storage
cargo test --frozen --features vct
cargo test --frozen --all-features
cargo clippy --frozen --all-features --all-targets -- -D warnings
cargo tree --frozen --all-features -e normal -i libsqlite3-sys
```

Expect the following checks. The tree should show one SQLite binding shared by SQLx and VCT. The PostgreSQL test is explicitly ignored until a disposable instance is selected.

| Features | What must pass |
| --- | --- |
| Default | The native Claude test reads a partial line, its completion, duplicates and a distinct request. Two increments of 80 yield 160 on all three outputs |
| `storage` | Default plus a file-backed SQLite checkpoint read after closing and reopening the database |
| `vct` | Replace the native Claude reader with three synthetic files parsed through VCT's usage-only interface. Check all three named series on every output |
| Both | The parser, SQLx drivers and telemetry libraries coexist in one linked test executable |

### Optional PostgreSQL check

Use a disposable cluster with `initdb` and `pg_ctl` on PATH. Run from this directory in a subshell. The private directory contains the Unix socket, and TCP listening is disabled. The test uses a temporary table and runs two inserts with the same key. The expected sum is 80. No existing database, host configuration or provider account is required.

```sh
(
  set -eu
  work=$(mktemp -d /tmp/usage-pg.XXXXXXXX)
  export TRIAL_PG_SOCKET="$work"
  initdb -D "$work/db" -U trial --auth-local=trust --auth-host=reject --encoding=UTF8 --locale=C
  pg_ctl -D "$work/db" -l "$work/server.log" \
    -o "-c listen_addresses='' -c unix_socket_permissions=0700 -k $work -p 5432" -w start
  trap 'pg_ctl -D "$work/db" -m fast -w stop && rm -r -- "$work"' EXIT
  cargo test --frozen --all-features -- --include-ignored
)
```

Expect three passing tests, zero ignored, followed by a stopped server. If shutdown fails, retain the private directory for investigation.

## What the tests established

On 2026-12-12, Linux x86-64, rustc and Cargo 1.100.1, the four feature combinations above passed. The full suite also passed against a disposable PostgreSQL 18.7 cluster.

- **One instrument, three outputs.** A single SDK meter provider uses a Prometheus reader and two periodic exporters. Axum serves the scrape and receives binary OTLP/HTTP. Tonic serves the official generated metrics service. The test decodes both protobuf payloads and checks unit, cumulative monotonic sum, attributes and values. The scrape checks the exact bounded labels and one `_total` suffix. The test model alias is fixed to `demo`.
- **Provider evidence.** Claude repeats an identical request in one file and must produce 80 once. Codex supplies a running and last usage of 17 in one record. The agy interactive transcript reports 31 output tokens. The same three values reached all outputs. No VCT quota commands or real user sessions were used.
- **Storage evidence.** SQLx 0.9.1 and VCT 3.8.0 share `libsqlite3-sys 0.39.1` via `sqlx-sqlite 0.9.1` and `rusqlite 0.41.1`. The storage probes are independent of the wire test. They prove driver linkage, checkpoint persistence and a unique-key replay in PostgreSQL.
- **Compiled scope.** The application dependencies in the manifest are resolved and compiled. The tests exercise selected library interfaces. They do not exercise a complete CLI, configuration loader or daemon.

### Failures that changed the selection

| Experiment | Observation and decision |
| --- | --- |
| OTLP `reqwest-client` with the SDK's ordinary periodic reader | The graph compiled. Forced flush panicked in async Reqwest because the reader thread had no Tokio reactor. Use `reqwest-blocking-client` with this reader and construct the client, flush and shut down on blocking workers. Recheck feature unification when adding HTTP clients |
| SQLx SQLite 0.9.1 with direct `rusqlite 0.44` | Cargo rejected overlapping native SQLite links. The SQLx dependency requires a binding below 0.41, while this rusqlite release requires 0.41. Avoid the extra direct driver |
| VCT 3.8.0 with [Tokscale Core 4.25.0](https://github.com/junhoyeo/tokscale/tree/292f84c4881560a3a77c492b2409b45fa56ac4a1/crates/tokscale-core) | Cargo rejected their incompatible rusqlite requirements, 0.41 and 0.32. A separate Tokscale build with SQLx compiled and parsed synthetic Claude and Codex samples. Keep it outside this graph. The [follow-up trial](../parser-comparison/README.md) now exercises the agy database reader |

The alternative builds used disposable manifests. To repeat the resolution comparisons, copy the package to a scratch directory, omit the optional VCT dependency and feature for the direct-driver case, add the indicated dependency, and run `cargo generate-lockfile`. For the two-parser conflict keep VCT and add Tokscale from the pinned checkout. Merely disabling a feature can still leave an optional dependency in Cargo's resolution.

## Limits

This test verifies a synthetic counter on localhost. It does not establish safe operation on real histories, per-event identity across files, reliable incremental catch-up, provider quota behavior, histogram forwarding, remote TLS, crash recovery, hybrid synchronization or a Grafana dashboard. Trace code can enter the graph through the OTLP HTTP feature even with default features disabled. The trial configures only metrics. Repeat the locked matrix and privacy checks before promoting any parser to the application.
