# Choosing a live usage reader

**Start with our own incremental Claude reader.** Keep the exporter responsible for file positions, request identity, corrections, privacy and delivery. Qualify Tokscale's per-file readers for other providers as each one comes online. The choice can differ by provider. The full-history scan remains useful for offline verification.

## Evidence from the 2026-12-12 trial

The [original measurements](results/) used synthetic data and separate Rust 1.100.1 release builds on Linux x86-64. Each benchmark process began with 64 freshly generated 32 MiB Claude files, totaling 131,072 records and 2 GiB. They could be in the OS page cache. Each record was 16 KiB. The times below are wall-clock medians over three initial scans, nine unchanged scans and nine single-record appends per reader. Peak RSS is the largest observed process high-water mark. These figures describe the reader probes, excluding the telemetry service and fixture generator.

| Reader | Initial scan | Unchanged | Append | Logical bytes read per append | Peak RSS | Cross-file copy |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| [Native byte offsets](../compatibility/native.rs) | 524 ms | 0.144 ms | 0.143 ms | 16 KiB | 31.0 MiB | Correct |
| [Tokscale per file with our change detector and deduplication](examples/bench-file.rs) | 737 ms | 0.138 ms | 11.503 ms | 32 MiB | 20.2 MiB | Correct |
| [Tokscale unified history with persistent cache](examples/bench-tok.rs) | 1,262 ms | 198.780 ms | 213.721 ms | 50.6 MiB | 197.4 MiB | Correct |
| [VCT aggregate with persistent ledger](../compatibility/examples/bench-vct.rs) | 570 ms | 0.355 ms | 15.590 ms | 32.1 MiB | 8.2 MiB | +80 tokens |

The native reader consumed roughly the newly appended bytes. The per-file wrapper reopened the entire changed file but used less peak memory. The readers perform different work. Tokscale's unified API returns individual messages, VCT aggregates by model and the native control extracts only the keys and output count it needs. Logical reads are Linux process `rchar` differences, including other reads and the scan trigger. They do not measure physical disk I/O.

**Accuracy.** All readers started at 10,485,760 output tokens. Three new requests added 240 tokens. A duplicate in the same file correctly added zero. Copying that response into a second session should leave 10,486,000. VCT reported 10,486,080 in all three runs. The same +80 discrepancy remained after a later upward revision from 80 to 90. This concerns VCT's aggregate API on this fixture. Both custom controls assume append-only inputs and use the largest observed count per identity. Neither rule is safe for arbitrary corrections.

**Scope.** The large benchmark covers Claude only. It says nothing about Codex fork baselines or live agy databases. The test readers have no durable recovery, account partitioning or general rotation logic. Keep them out of production. A different reader can replace one provider when it preserves the same identities, units and privacy, handles ambiguous or decreasing counts, and meets the target on representative data.

## Reproduce the comparison

Run from this directory with Linux, Python 3, bubblewrap with working network namespaces, Rust via rustup, a C/C++ toolchain, OpenSSL development files and system CA certificates. Use a clean shell without personal telemetry overrides. The benchmarks run with an isolated home, synthetic files, two Rayon threads and a separate network namespace. Cargo fetches dependencies at build time. Budget space for release builds plus one generated history at a time.

Only Python is required to read the archived results.

```sh
python3 compare.py --summary results/*.jsonl
```

Build both independent graphs and run a small comparison. Use a shared target directory for the example executables. Both packages use the [repository toolchain](../../rust-toolchain.toml). The two packages have separate locks because the parsers require incompatible native SQLite bindings. The agy fixture uses rusqlite 0.32 to match Tokscale. A trial with rusqlite 0.44 failed Cargo resolution because it requires libsqlite3-sys 0.41 while the pinned Tokscale requires 0.30 through rusqlite. Recheck when Tokscale updates its SQLite dependency.

```sh
export CARGO_TARGET_DIR="$PWD/target"
for package in ../compatibility .; do
  (cd "$package" && cargo build --locked --all-features --release --examples)
done
python3 compare.py --target "$CARGO_TARGET_DIR" > "$CARGO_TARGET_DIR/small.jsonl"
python3 compare.py --summary "$CARGO_TARGET_DIR/small.jsonl"
```

For the full comparison, add `--full` to the generation command. Expect 120 observations across four readers. Each run ends with the same-file repeat, cross-file copy and correction. The summary prints discrepancies, including the known VCT overcount. Check correctness before comparing timings. The original trial ran the file wrapper separately after rotating the other three readers. The packaged runner rotates all four and shares the native trial reader with the wire test. Expect timing variation.

## End-to-end counter checks

```sh
(cd ../compatibility && cargo test --locked)
(cd ../compatibility && cargo test --locked --all-features)
cargo test --locked --all-features
```

The [shared wire check](../common/mod.rs) serves the Prometheus scrape and receives OTLP HTTP/protobuf and gRPC on loopback. It verifies the same cumulative counter and bounded labels on all three outputs.

- The native control reads a partially written record, its completion, same-file and cross-file duplicates, and a second distinct request. Expect two contributions of 80 and a final cumulative sum of 160.
- VCT Core 3.8.0 and [Tokscale Core 4.25.0](https://github.com/junhoyeo/tokscale/tree/292f84c4881560a3a77c492b2409b45fa56ac4a1/crates/tokscale-core) both delivered Claude 80, Codex 17 and agy 31. VCT reads an interactive agy transcript. Tokscale reads an independently generated SQLite fixture with protobuf generation data. Its additional test reads committed rows while a WAL writer remains open and checks 31 visible and 7 reasoning tokens separately.
- The SQLite reopen check passed with each graph. The optional PostgreSQL server check is excluded from the comparison. See the [original dependency trial](../compatibility/README.md) for its separate procedure.
- In an isolated filesystem without the trust directory, the VCT graph failed to construct the HTTP client. Restoring system CA roots allowed both graphs to pass even though the tested endpoints were plain loopback HTTP. Include trust roots in packaging tests.

[Original wire output](results/wire.log) predates the shared test module. This trial covers synthetic data. A real source, crash recovery, privacy validation and a Grafana backend readback remain [release checks](../../docs/roadmap.md).

## Additional live input probe

Run `cargo run --locked --all-features --example live-inputs` here. On Linux x86-64 with Rust 1.100.1 and the same pinned MIT-licensed Tokscale, the [probe](examples/live-inputs.rs) returned one Codex row totaling 120, then two totaling 200 after a repeated 200 snapshot. A separate child file with fork metadata and the same two totals also returned 200. The difference for the parent is the expected 80. Adding the per-file results would credit the inherited 200 again. This tests the per-file entry point in isolation, not the unified history implementation.

The agy database entry point returned zero rows for a JSONL transcript containing 31 output tokens. Its earlier successful SQLite generation and WAL tests above still make it useful for a future database adapter. Keep it outside the live dependency graph until that coverage is needed and it passes incremental, privacy and recovery tests. The native live reader accepts the transcript, requires a configured conversation scope and does not infer visible versus reasoning tokens.

## OpenCode fork and provider trial

Run `cargo run --locked --all-features --example opencode` here. The [probe](examples/opencode.rs) creates a temporary SQLite database and keeps the WAL writer open during both reads. The default run needs no CLI or credentials. It uses a subset of OpenCode 2.5.1's [session tables](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/core/src/session/sql.ts#L28-L105) and [assistant fields](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/schema/src/session-message.ts#L224-L253).

For the independent CLI check, pass the absolute path to a verified [OpenCode 2.5.1 Linux x64 executable](https://github.com/anomalyco/opencode/releases/tag/v2.5.1). The tested `opencode-linux-x64.tar.gz` had SHA-256 `44fb9fb3de611c98ea42a1f5b5fc016952044f69afafd392b86f867b64291def`. This mode requires Bubblewrap. It runs `opencode stats --standalone --year 2026 --models --cost --json` with a temporary home and isolated network, first to create the real schema and again after inserting the synthetic rows.

```sh
cargo run --locked --all-features --example opencode -- /absolute/path/to/opencode
```

OpenCode [copies settled messages into forks](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/core/src/session/projector.ts#L219-L255) with new IDs and the old creation times. Its [statistics query](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/core/src/session/stats.ts#L123-L145) excludes messages created before a fork began. This matters when the original parent is absent and no matching ID exists to suppress a copy.

The synthetic child contains one inherited step and one new step. A separate session uses the same model with the same timestamp and counts through a different provider. Each new step contributes 400 input + 600 cache reads + 0 cache writes + 50 output + 30 reasoning = 1,080 tokens under the [upstream token definition](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/schema/src/token-usage.ts#L5-L16).

| Linux x86-64, Rust 1.100.1, 2026-12-15 UTC | Rows | Tokens |
| --- | ---: | ---: |
| OpenCode 2.5.1 CLI statistics | 2 | 2,160 |
| Read-only SQL following the OpenCode fork rule | 2 | 2,160 |
| [Tokscale 4.25.0 SQLite parser](https://github.com/junhoyeo/tokscale/blob/292f84c4881560a3a77c492b2409b45fa56ac4a1/crates/tokscale-core/src/sessions/opencode.rs#L27-L49) before filtering | 3 | 3,240 |
| Tokscale rows matched to eligible SQL message IDs | 2 | 2,160 |

Both eligible rows retained their separate provider and model fields. SQL distinguished an explicit zero cost from an absent cost. The CLI returned zero for both provider groups. Neither establishes the payment method. The additional Tokscale row was the pre-fork copy. The probe reports any such extra row so an upstream improvement can change the comparison.

Start with a native read-only query for [OpenCode](../../docs/v0.2.md#opencode). The standalone Tokscale function would still require independent fork filtering. This trial covers a static synthetic snapshot only. It does not exercise Tokscale's unified history or internal incremental scan, a real inference request, provider billing, concurrent updates or exporter delivery.

## OpenCode live reader

A follow-up on 2026-12-16 UTC used Linux x86-64 and Rust 1.100.1 release builds. The [native reader](../../src/opencode.rs) ran against the same synthetic fork pattern in a database created by the isolated OpenCode 2.5.1 CLI above. The writer committed after the reader was ready. The live counter and independent CLI statistics both returned 800 input, 1,200 cache reads, zero cache writes, 100 output and 60 reasoning tokens. The [disposable stack](../../examples/README.md#opencode-and-codex) checked the two service groups alongside Codex.

For the polling comparison, keep a SQLite WAL writer open. Populate 2,048 eligible assistant rows alternating between the two services and one earlier inherited copy. Give each a distinct primary key and creation time, the same update time, 400 input, 600 cache reads, zero cache writes, 50 output and 30 reasoning per step and 2 KiB of synthetic text. Start the exporter with a fresh state directory and a 50 ms poll setting. The database reader enforces a 500 ms minimum. Call the pinned standalone Tokscale function once, then five times about 520 ms apart. Commit one more eligible row and check the scrape every 10 ms. Run the parser once more.

| One local comparison | Native exporter process | Tokscale 4.25.0 parser process |
| --- | --- | --- |
| Initial observation | Ready in 141 ms after 2,049 source rows, zero live tokens | 2,049 rows in 12.131 ms, including the copy |
| Unchanged | Zero additional bytes in 2.667 seconds | 16,920,678 bytes per call, median 12.189 ms |
| After commit | 28,689 bytes, +1,080 visible in 386 ms | 16,928,870 bytes, all 2,050 rows in 12.727 ms |
| Largest sampled process high-water mark | 16,584 KiB | 10,856 KiB |

Bytes are Linux process `rchar` deltas. Page cache, mapped reads, metadata calls and disk traffic can differ. The native result includes a running HTTP server, persistent reservations and polling delay. The comparison times the parser call directly in a warm helper. Use these numbers for read amplification on this fixture only. The native reader checks [SQLite data_version](https://www.sqlite.org/pragma.html#pragma_data_version) on a single connection. It rechecks unfinished rows even when an update leaves the timestamp unchanged.

As a collision control, give the eligible messages the same creation and completion times, leaving primary keys distinct and omitting redundant IDs in the JSON payload. The standalone parser returned just three rows including the copy. The exporter processed 2,049 source rows. A separate [live regression](../../tests/live/opencode.rs) verifies distinct same-service completions with identical times and counts each earn credit. Keep the native reader. Revisit if a supported incremental interface preserves primary keys, filters forks and handles in-place completions with comparable read volume. These tests cover neither Tokscale's internal incremental path nor real user activity.

## OpenCode settlement and price coverage

On 2026-12-18 UTC the [fork probe](examples/opencode.rs) ran against the verified Linux x86-64 archives for [2.5.1](#opencode-fork-and-provider-trial) and [2.6.3](https://github.com/anomalyco/opencode/releases/tag/v2.6.3). The latter archive, `opencode-linux-x64.tar.gz`, had SHA-256 `26959fd66d96c5d9241d308725a98abfdece1937174198f5a400418b2f4a7d30`. Both CLIs created their own schemas in disposable homes. All input rows were synthetic. Bubblewrap isolated both programs from external networks. No provider calls or credentials were needed.

From this directory, pass two absolute paths to include the v0.2 exporter checks. The original zero- and one-argument modes still work.

```sh
cargo run --locked --all-features --example opencode -- \
  /absolute/path/to/opencode /absolute/path/to/agent-usage-exporter
```

The original fork comparison held on both releases. Each CLI reported 2,160 tokens. Tokscale 4.25.0 returned 3,240 before removing the inherited row. The second phase reused those synthetic rows with one `opencode` and one `opencode-go` route, removed the Go completion timestamp and supplied a synthetic marker for the new optional [credential reference](https://github.com/anomalyco/opencode/blob/v2.6.3/packages/schema/src/session-message.ts#L225-L254). The common model is a pricing control. The test makes no claim about model availability on either service.

| Same committed database | OpenCode statistics | Exporter history |
| --- | --- | --- |
| Both rows have counts, only one finished | 2 steps, 2,160 tokens | 1 accepted, 1 unfinished, 1 inherited, 1,080 tokens |
| Complete Go in place | 2 steps, unchanged counts | 1 newly accepted, 2,160 total |
| Replay unchanged | Same source | 0 accepted, 2 repeats, 2,160 verified |

The [2.6.3 query](https://github.com/anomalyco/opencode/blob/v2.6.3/packages/core/src/session/stats.ts#L119-L163) counts assistant rows by creation time. The exporter credits complete counts at settlement. The fixture prices only the `opencode` route at one nanodollar per token. Its 1,080 tokens yielded 1,080 nanodollars. Go retained 1,080 unpriced tokens under `unknown`. Billing method remained unknown for all 2,160. The marker was absent from the ledger and CLI output. Neither assistant-only count establishes coverage of [separate compaction requests](https://github.com/anomalyco/opencode/blob/v2.6.3/packages/schema/src/session-message.ts#L261-L291).

A separate local live check with the 2.6.3 schema and a WAL writer established a zero baseline on two settled rows. Appending one new 1,080-token message per route yielded 2,160 classified tokens in the raw scrape, split equally between `opencode` and `unknown`. No credential marker or quota ratio appeared. This check covered the local scrape. The earlier [multi-output exercise](../../examples/README.md#opencode-and-codex) uses a synthetic schema subset.
