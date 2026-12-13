# Private candidate measurements

The synthetic benchmarks below ran on a Linux x86-64 VM on 2026-12-12. The VM reported Ubuntu 26.04.1, 10 vCPUs and 18.96 GiB of memory. The separate provider check is identified explicitly. The release build used Rust 1.100.1. Database and source files were on the same virtual disk. The tests did not evict the OS page cache.

## Retention lookup

A synthetic in-memory SQLite comparison used one scope with 20,000 queued revisions and a page of 256 eligible events, each with one pending revision. The median of three executions of the candidate query was 261.357 ms with the schema at `36600cb` and 0.154 ms with the additional `(scope, event_id)` index. Both selected the same rows and counts. The [regression](../tests/history/reservations.rs) checks the query plan on a reopened store. The measurement excludes index creation, full ledger verification, writes and disk I/O.

## One synthetic year

At revision `59ceeb0`, each command imported the same 10 GiB file into a fresh store. The three runs overlapped on the VM, so these figures describe operation under contention and cannot rank database engines. PostgreSQL 18.7 used a private Unix socket and default durability. The hybrid writer was disconnected and allowed up to 1,100,000 pending revisions. The default ceiling is lower.

| Observation | SQLite | PostgreSQL | Hybrid local |
| --- | ---: | ---: | ---: |
| Import, seconds | 351.23 | 325.38 | 649.14 |
| Seconds per GiB | 35.12 | 32.54 | 64.91 |
| Import peak process RSS, KiB | 12,452 | 9,384 | 12,848 |
| Repeat import, seconds at 0.01 s resolution | <0.01 | <0.01 | 0.04 |
| Storage bytes per million events, rounded | 1,527,132,813 | 1,709,328,125 | 1,984,640,625 |
| Full-year daily JSON report, three successive runs, seconds | 15.49, 5.92, 6.01 | 4.22, 3.56, 3.48 | 11.52, 5.61, 5.61 |

All three accepted 1,048,576 events. Reopening read zero new rows. Every full-year report returned 365 daily groups and 1,132,462,080 tokens. The hybrid report showed all 1,048,576 pending deliveries. Disk measurements use SQLite file length or PostgreSQL total relation size including indexes for the application's tables. They exclude sources, backups, write-ahead logs and temporary space. RSS excludes server processes. The first read and later reads differ markedly. Use a bounded reporting interval for interactive work.

Recreate the input in a fresh private scratch directory with at least 15 GiB free per isolated run. The following script writes a **10 GiB** file. Adjust the event count for smaller checks.

```python
import datetime
import json
count = 1048576
with open("year.jsonl", "xb") as f:
    for i in range(count):
        day = datetime.date(2025, 1, 1) + datetime.timedelta(days=i*365//count)
        row = dict(timestamp=f"{day}T12:00:00Z", type="assistant", requestId=f"r{i}",
                   message=dict(id=f"m{i}", model="demo", usage=dict(input_tokens=400,
                   cache_read_input_tokens=600, output_tokens=80), content=""))
        line = json.dumps(row, separators=(",", ":")).encode()
        f.write(line[:-3] + b"x" * (10239-len(line)) + line[-3:] + b"\n")
```

Use the [same storage flags](history.md) for each command. Measure `ai-exporter import --claude year.jsonl` twice, then `ai-exporter report --since 2025-01-01 --until 2026-01-01 --daily` three times. Use GNU time with elapsed seconds and peak RSS. Check the actual event and token totals before comparing resource use.

## Backlog and recovery

The final 20,110 records approximate a week by volume. They crossed eight calendar dates. Hybrid ingested them offline in 6.66 seconds. The three local reports took 0.13, 0.12 and 0.11 seconds. Sync delivered and acknowledged 20,110 revisions in 9.37 seconds on a local PostgreSQL socket. The destination reported 21,718,800 tokens. A separate 1,024-event socket trace at `2396169` counted 1,643,530 outbound and 132,425 inbound bytes including protocol setup. This is roughly 1,605 bytes sent per revision. Actual network latency, TLS overhead and bandwidth remain unmeasured.

At 700,000 pending revisions, counting the queue took 29–63 ms per batch. Keeping the remaining capacity under the existing exclusive local writer lock avoids rescanning the whole queue. The cache updates on commit, invalidates after delivery and is rebuilt on restart. A paired append trial started from four independent copies of the completed hybrid database above. Each append added 5,100 new 10 KiB rows. In execution order the results were `82ae107` 5.16 s, `2396169` 2.74 s, `2396169` 2.19 s and `82ae107` 4.69 s. The full-year timings above predate the optimization.

## Live collection during import

With the same build and parallel historical activity, a fresh 3,277-row Claude input at 10 KiB per row took 689 ms to reach reader up at 100 ms polling. A scrape contained 22 sample series. In four idle seconds the process used one 10 ms CPU tick, about 0.25% of one core. Peak RSS was 13,996 KiB. A 4,096-row burst added 327,680 output tokens in 919 ms while a five-worker client pool performed 400 loopback scrapes. Median, p95 and p99 request durations were 1.21, 2.14 and 2.85 ms. This includes client-side overhead. It excludes the collection stack and browser refresh. The [stack checks](../examples/README.md) separately measure sequential backend and Grafana query visibility.

## Privacy and upgrade checks

On the same VM, revision `7c3a77f` passed 33 default tests. The two native mappings test put a marker inside an incoming resource array and untrusted point attributes, then inspected the response, scrape, decoded downstream gRPC batches and SQLite file after termination. Unsupported log and trace paths returned 404. Additional fixtures cover malformed encoding, excessive point and stream counts, hostile labels, overlong rows, copied and truncated files, symlink ancestors, permission errors and a second writer. The report API tested two accounts and rejected attempts to select another account. The [offline check](../examples/offline.py) traced file and network access in a separate namespace and tested a full 1 MiB filesystem. A failed retention transaction preserved 80 tokens until a successful retry. There is no diagnostic bundle or raw-record replay table to inspect.

The older `d1e1ef0` output checkpoint resumed with 50 output and 30 reasoning. The following interval classified 1,080 after establishing the new input baseline. A separate build of `9bee27f` supplied a private TOML profile accepted by doctor and a checkpoint that already included input. The candidate classified 1,080 immediately on that upgrade. The earlier dashboard from `9bee27f` and Collector 0.166.0 passed the classified, reported and unclassified comparisons with synthetic native Claude input. New quota and cost panels were absent in that dashboard. Doctor rejected synthetic live schema 777 without changing its bytes. Historical schema 2 and delivery protocol 0 also failed safely in the [recovery tests](../ci/verify-postgres). Other older combinations remain unqualified.

The two `7c3a77f` Docker archive layers were extracted and run with only a read-only executable, private tmpfs, proc and device mounts under UID and GID 65532 with networking isolated. Arm64 used a static QEMU binary. Both returned 33,511 synthetic tokens. With the monitoring stack the same executables returned 1,105, 1,080 and 1,031 tokens. These tests exercise isolated root filesystems and the packaged bytes. The hosted jobs separately load the archives in Docker and exercise [Compose](../ci/demo-smoke). A Docker daemon and native arm64 hardware were unavailable locally.

## Concurrent first start

The first [hosted full workflow](https://github.com/latent-sre/agent-usage-exporter/actions/runs/48963242781) at `68e65ce` failed during replica synchronization. On PostgreSQL 18.7 a local reproduction with twelve simultaneous writers against a fresh database produced eleven catalog uniqueness errors. Serializing schema creation alone still allowed an index lock to deadlock against a writer. The fix takes a transaction-scoped advisory lock, checks for the schema, and runs initialization only for a new database. The first-start transaction finishes before event processing. Three independent local clusters then accepted all twelve writers. The [database regression](../ci/verify-postgres) checks for one accepted event and eleven suppressed repeats before exercising migrations, version rejection and TLS recovery.

## SQLite reopen under contention

The [next full run](https://github.com/latent-sre/agent-usage-exporter/actions/runs/48963784812) passed PostgreSQL and arm64, including Docker Compose. The amd64 musl test failed on the synthetic demo. A diagnostic build of `59a02fb` reproduced five SQLite busy errors in 300 runs on disk, using five concurrent demo processes restricted to two vCPUs. A tmpfs run had not exposed the issue. Each process had its own fixture and database.

The importer now awaits rollback on an empty pass and waits for the SQLite worker to close before releasing the directory lock. The demo also closes both stores before cleanup. The same 300-run on-disk check passed without retries. The standard integration test retains the import, immediate reopen and delivery sequence.

## Build paths and oversized records

On Linux amd64 with Rust 1.100.1, the [path check](../SECURITY.md#build-path-privacy) rejected the previous local release executables. At `306d13b` it accepted the default release build and the amd64 and arm64 musl packages. The native and Docker bytes matched on both architectures. The cross-built arm64 demo ran under QEMU. Compiled C dependencies can retain paths in debug symbols. Keep debug builds out of distribution.

The [live regression](../tests/live.rs) used synthetic rows larger than two input buffers. Before the change, two content rows marked token collection unhealthy. The revised reader counted the rows without decoding their bodies. An oversized usage event and an unknown event still triggered two errors. A subsequent valid snapshot recovered the reader and contributed exactly 80 tokens.

## Antigravity CLI provider check

On 2026-12-12, the Linux amd64 build at `306d13b` observed one fresh Antigravity CLI 1.5.29 print-mode turn using a synthetic prompt. The completed planner step and final result agreed on inclusive output. The watched transcript, authenticated scrape, Alloy, Prometheus and provisioned Grafana query all matched that increment. The transcript did not provide the full input breakdown.

A separate isolated process replayed the final JSON result twice. The scrape and decoded cumulative OTLP/HTTP and OTLP/gRPC points matched the reported input, output and total once. These are alternative representations of the same turn. Never sum them. No provider-native OTLP signal, multi-turn recovery or other CLI version was tested.
