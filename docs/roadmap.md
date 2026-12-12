# v0.1 release plan

**Build the exporter first.** The first usable result is a verified Grafana panel and an independently verified OTLP stream from a single host. Start with one provider and one output-token counter, then repeat the same checks for all three providers. Each step should produce something an operator can run.

This is a plan. Check boxes only after recording the tested revision, environment and observed results. The milestones set implementation order within v0.1. The first export can ship as a preview while the remaining release work continues.

**Current scope.** The owner requested synthetic fixtures only and left the license, public identity and security contact undecided. Build and test the private v0.1 candidate in the [single release PR](../CONTRIBUTING.md#v01-release-work). Keep provider-account trials and public release steps as deferred gates. Do not use real sessions, spend quota, deploy or publish as part of this work.

## 1. Get one real measurement through both outputs

**Development progress.** The [local binary](preview.md) now has a [synthetic replay suite](../tests/live.rs) and a [GitHub Actions workflow](../.github/workflows/verify.yml). Native Claude, Codex and agy readers share a checkpoint and output path. The [reader comparison](../trials/parser-comparison/README.md) includes Codex inheritance and interactive agy coverage. Real turn verification, the complete privacy suite and the release gates below remain open.

- [x] Verify synthetic file and protocol deltas. On 2026-12-12, Linux x86-64 with Rust 1.100.1, revision `74f8261` passed four process tests including a kill/restart, incomplete lines, duplicates, a failed HTTP sink and decoded OTLP/gRPC and HTTP points. The [disposable dashboard test](../examples/README.md) on that revision matched Claude +80, Codex +80 and agy +31 through Alloy 1.22.1, Prometheus 3.17.0, Grafana 13.4.0 and separate Collector 0.167.0 pipelines. Chromium displayed 80, 81 (one warm-up token) and 31. The first browser pass exposed absent push error series before the first failure.
- [ ] Start the Rust binary with our own incremental Claude reader, one explicitly selected read-only source and a synthetic fixture. Use a bounded reader, approved measurements and labels, local checkpoint state and a loopback scrape endpoint. Run the synthetic replay in CI from the first change. Establish a baseline before accepting live increments. Pass the [privacy checks](../SECURITY.md) with synthetic inputs before using real records.
- [ ] Follow the [first export walkthrough](telemetry.md) from a new Claude Code turn through the Prometheus scrape, Alloy, a backend query and a provisioned Grafana panel. Match its output-token delta against the source.
- [x] Send the same normalized measurement to an independent OTLP receiver. Inspect the decoded points. Repeat with synthetic native Claude OTLP input and the file reader enabled together. At `d0d9802` on the system above, the [native mode](../examples/README.md) sent the same 120 → 200 interval from a second Collector over HTTP and gRPC alongside the file observation. Raw scrape, Prometheus, Grafana query and both Collector outputs each showed +80. The [protocol tests](../tests/live.rs) check monotonicity, cumulative temporality, timestamps, units, labels and values. Real clients still require separate verification.
- [ ] Repeat the path for Codex and agy with their own input semantics. Evaluate Tokscale per provider under the [reader selection criteria](decisions.md) before committing to additional custom parsers. Use synthetic records in CI and verify each supported CLI locally with private data kept on the operator's machine. Record gaps in native signal support.

## 2. Make export reliable and diagnosable

**Tested preview.** On 2026-12-12, `d0d9802` passed six Linux process tests. The Codex 120 → 200, rotate to 120, then 280 regression previously credited 240. Session checkpoints reduced it to the expected 160. Unauthorized input, overlap, out-of-order points, reset, replay and partial rejection were also exercised. The [checkpoint abort test](../tests/live.rs) against this binary then verified rollback before publication and a single +80 after recovery. The original Forgejo workflow was tested locally. Its remote execution was unconfirmed before the move to GitHub.

The [stack check](../examples/README.md) completed the second set of sequential comparisons within 0.81 seconds in one local file run and one native-input run. This includes polling and backend query time. Browser refresh is separate. Chromium on `536d87e` showed all three readers up, numeric freshness and zero errors for each healthy destination. No end-to-end latency percentile or real provider coverage follows from these runs.

- [x] Verify [token classes and independent totals](metrics.md#token-consumption) on synthetic data. Revision `5aa09f5` on Linux x86-64 with Rust 1.100.1 passed nine tests. The [stack replay](../examples/README.md) matched Claude +1,105, Codex +1,117 including 37 unclassified and agy +31 at the scrape, Prometheus, Grafana and two Collector outputs. The same observations passed with native Claude input and the matching file enabled. Chromium showed 1,118 reported for Codex after a one-token warm-up. An upgrade from `d1e1ef0` retained output deltas and established new input baselines. A restart regression with a total-only gap now credits 33 instead of 3.
- [x] Continue the [first preview metrics](metrics.md) where verified. On Linux x86-64 with Rust 1.100.1 on 2026-12-12, revision `f1c981b` passed 14 tests including Codex quota expiry, same-window buckets, session and turn deduplication, version filtering and feature health. Chromium displayed 35% weekly and 75% five-hour remaining, one session and one completed turn. Other providers have narrower coverage.
- [x] Bound and exercise OTLP delivery on Linux amd64 with Rust 1.100.1. At `e00b465` the ten tests included a 64-point queue, one-second HTTP 503 delay, identical retry, overflow, terminal 400, recovery and gRPC progress during an HTTP outage. The [native stack proof](../examples/README.md) retained all expected deltas. Delivery is process-local and does not guarantee exactly-once receipt.
- [ ] Check idle activity versus reader failure and partial capability loss. Assert point delivery, rejections, retries, queue pressure and drops per destination. Test two buckets sharing one window, a total-only record and overlapping reasoning or cache subtotals. Surface unknown account, bucket and token semantics explicitly. Keep later metric families outside the first preview.
- [x] Exercise the [minimum operator workflow](preview.md). Revision `9bee27f` passed 12 Linux process tests including private configuration, read-only discovery, diagnostics, serving, malformed data, missing files and unauthorized clients. Revision `f1c981b` added a stale quota alongside healthy tokens.
- [x] Receive and export HTTP/protobuf and gRPC. On the same system `f1c981b` matched the fixture in file mode and with native Claude over both transports through Collector 0.167.0 and Alloy 1.22.1. The [test](../examples/README.md) checked the authenticated scrape, Prometheus 3.17.0, Grafana 13.4.0 and independent decoded exports.
- [x] Exercise concurrent submissions, resets, gaps, repeated batches, ordering, delta and cumulative intervals and loop prevention. On the system above `4693c99` passed 15 process tests including duplicate concurrent delivery, exactly one gap, rejection of the exporter's own instrument, a 513-point input and the 1,024-stream cap. The [Codex histogram test](../examples/README.md) delivered 1,080 once across both transports with Collector and Alloy and the matching file enabled. Producers sharing indistinguishable dimensions remain unsupported.
- [x] Verify historical replay and independent delivery. At `cb43129` on the system above, 17 process tests passed. A 90-day-old row appended with two fresh 40-token rows left the live count at 80 and retained the latest timestamp. The blocked HTTP destination test kept gRPC moving. The [offline test](../examples/README.md) filled a 1 MiB tmpfs, observed zero credit until recovery and one +80 after freeing space. No marker was found in state, scrape or process output.
- [x] Verify restart, rotation, copies, incomplete writes and source changes. The Linux `ca32314` suite retained the earlier process regressions, including a repeated 120 → 200 → 280 Codex history with the intermediate snapshot absent from the copy. It credited 160 instead of 240. The dashboard tests above cover freshness, errors and missing measurements.
- [ ] Package a repeatable local example for the binary, Alloy or an OpenTelemetry Collector, Prometheus and Grafana. Measure source-to-panel delay and resource use under load. Repeat the proof from a clean installation.

**First milestone exit.** Complete sections 1 and 2 before expanding the product. Keep only the state needed for safe collection, replay suppression, bounded delivery and recovery on this path. Full database migrations, shared synchronization, cost reporting, a reporting API and the embedded UI are independent of the first export.

## 3. Expand from live measurements to historical accounting

The [stack replay](../examples/README.md) at `4d88258` on 2026-12-12, Linux x86-64 and Rust 1.100.1, matched Claude +1,105, Codex +1,080 via histogram sums and agy +1,031 via streaming headless JSON. Eighteen synthetic process tests passed. The agy run used one fresh conversation. Resumed headless conversations cannot be separated reliably.

- [x] Verify the [historical request example](accounting.md) using the [Rust replay suite](../tests/history.rs). On 2026-12-12, Linux x86-64, Rust 1.100.1, revision `ca32314`, duplicate files naïvely yielded 2,160. The ledger counted 1,080 and retained the approved 1,090 after a delayed copy. Chicago's 23-hour spring day excluded the following midnight. Tests for quota and native overlap run independently in the live suite.
- [ ] Support recursive Claude history, archived and forked Codex history, interactive and headless agy inputs, and explicit generic OTel mappings. Publish a per-version capability matrix and report unsupported shapes.
- [ ] Detect sources without modifying them. Implement a bounded incremental reader, safe incomplete-line handling, corrections, project aliases and attribution for available workload types.
- [ ] Produce trustworthy token classes, quality indicators, time-zone-aware reports and an explanation for every exclusion. Keep observed usage, estimated costs, actual expenditure and capacity separate.
- [ ] Prove [account attribution and correction rules](accounting.md) for multiple profiles, an account switch and unknown history. Reserve optional task associations and preview parser or pricing corrections before applying them.

## 4. Prove durability and portability across stores

- [x] Run the same request replay against SQLite, PostgreSQL and hybrid. On the system above `ca32314` passed 23 default tests and two additional [socket-only PostgreSQL 18.7 tests](../ci/verify-postgres). Two installation identities shared one account while another account remained independent. The installations were simulated on one host.
- [ ] Pass the [outage and recovery scenarios](storage.md). Check for missing acknowledged events, duplicate retries and stalled queues after restarting each component.
- [ ] Demonstrate migration in both directions, offline catch-up, scope-aware deletion, consistent backups, scratch restoration and retention under disk pressure.
- [x] Verify delayed revisions and logical deletion for protocol v1 at `ca32314`. Lost acknowledgments replayed two duplicate receipts with zero extra usage. A returning writer failed to resurrect the deleted event. Unverified protocol versions, independent restores and physical erasure require separate checks.
- [x] Version the [delivery contract](storage.md) independently. At `a0f42b7` on Linux x86-64, Rust 1.100.1 and PostgreSQL 18.7, 25 default and three database tests passed. The disposable cluster refused protocol zero, preserved one pending delivery and accepted it only after restoring protocol one. A scoped round trip matched 1,090 tokens and the revision digest with two pending rows. A SQLite scratch restore retained checkpoints. A corrupted projection failed verification. Retention held pending data. Restore reconciliation for independently lost remote history and physical deletion remain open.

## 5. Complete the operator experience

- [ ] Implement [discovery, initialization, provider configuration preview and rollback](interfaces.md). Exercise with a pre-existing status line and managed settings.
- [x] Deliver CLI, JSON and CSV reports, [one scoped daily API](history.md#private-report-endpoint), [OpenAPI](openapi.json), configuration schema and diagnostics. On Linux x86-64, Rust 1.100.1, `6cac226` passed 27 default tests plus three PostgreSQL tests. The endpoint returned 80 from a selected account alongside an unrelated 900. Missing or incorrect credentials returned 401, a scope override returned 400 and POST returned 405. The local ledger bytes were unchanged.
- [x] Verify quota reset and expiry for supported Codex sources and [offline estimates](history.md#offline-estimates) for exact model IDs. Revision `78edfc2` on Linux x86-64, Rust 1.100.1, produced USD 0.00225 for an invented Claude rate table. Grafana, Prometheus and both OTLP transports matched the estimate and unpriced usage. Unknown models, aliases and absent timestamps remain unpriced. Model revisions beyond the explicit allowlist are unverified.
- [x] Provide the [demo and optional Compose lab](../examples/README.md#try-the-synthetic-month). At `59ceeb0`, Linux x86-64 with Rust 1.100.1, 62 deliveries yielded 32 events and 33,511 tokens. The isolated run had no provider directory lookups or network connections under strace. A fresh fixture with standalone Prometheus 3.17.0 and Grafana 13.4.0 using the Compose provisioning files reported zero then 80 after a repeated append. Compose 2.40.3 and promtool accepted the configurations. Docker execution remains unverified.
- [ ] Pass the [privacy tests](../SECURITY.md) and independently check that demo mode never reads personal history.
- [x] Ship [provisioning, dashboard and advisory alerts](../examples/README.md) for usage, estimated cost, quota, classified cache share and reader health. Promtool 3.17.0 passed all three alert rules and synthetic firing and recovery checks for `78edfc2`. The stack tests query the first-run baseline and subsequent usage. The cache ratio requires complete input classes.
- [ ] Define opt-in trace and log processing interfaces. Ship each signal only after proving privacy and interoperability. Keep it disabled otherwise and document the coverage.

## 6. Package, benchmark and qualify upgrades

The [private build workflow](../CONTRIBUTING.md#verification-and-private-delivery) targets Linux amd64 and arm64. The `ca32314` code produced 14,654,136-byte amd64 and 12,741,632-byte arm64 musl binaries. The arm64 build used Zig 0.17.1 as the C cross-compiler. Local umoci and Skopeo archives matched their binaries byte for byte and passed checksum, SBOM and unsigned provenance checks. Extracted binaries matched the native Codex and headless agy fixture via Alloy, amd64 natively and arm64 under QEMU 10.2.1. This is separate from Docker runtime, hosted arm64 and deployment qualification.

- [ ] Run portable CI checks for formatting, linting, synthetic replays, storage conformance, OTLP interoperability, dependencies, licenses and release artifacts. Keep the same commands usable locally.
- [ ] Preview upgrades with old configuration, database, sync peer, dashboard and collector versions. Report incompatible schemas and unsupported combinations before writing changes.
- [ ] Deliver Linux amd64 and arm64 binaries and container images, user and system service examples, upgrade notes and recovery documentation. Verify [native and container parity](decisions.md) using the same binary per platform. Exercise clean installations and upgrades on the advertised targets.
- [ ] Publish checksums, signed artifacts, a software bill of materials and dependency and license review. Record the public name, license, security contact and supported platforms before publication.
- [ ] Record results for each storage mode on specified hardware. Include cold starts, indexing, steady state, offline queues and concurrent scrapes. Measure import time per GiB, bytes per million events, series count, query latency over a year, sync bandwidth and catch-up time after a week offline.

### Initial packaging and resource observations

On 2026-12-12 the `d0d9802` Linux amd64 musl executable was 9,721,784 bytes. No Docker daemon was installed. A rootless Buildah attempt failed to create its namespace. Crane 0.22.1 assembled and validated an equivalent local Docker archive from scratch in an isolated network namespace. The extracted and native executable SHA-256 was `b7d4732e8aef0a6e8dd6911d08d1c317dfe66b3a245ee0cee43ef0735e076117`. The extracted executable passed the native-input stack check. Running the Dockerfile under Docker, mount isolation and arm64 are unverified.

A single synthetic run of that extracted binary used a separate network namespace without external connectivity on a Linux x86-64 Ryzen 9 9900X VM, a freshly written 32 MiB Claude file (2,048 newline-terminated, space-padded 16 KiB rows), private SQLite state and 250 ms polling. Startup to reader up took 181 ms. Peak RSS was 7,960 KiB and the 95th of 100 sequential loopback scrapes took 0.25 ms. An idle four-second sample showed no CPU ticks at the measurement resolution. Appending one 16 KiB row added 80 in 249 ms with a 16,912-byte process read-character delta including other reads. A retained-state restart examined just two added rows and credited only the new one. These warm-cache measurements exclude any background monitoring stack and do not establish sustained load targets.

The small isolated four-reader replay also reproduced the historical VCT +80 cross-file error. Original [results and workload](../trials/parser-comparison/README.md) remain separate from the service measurements.

### Candidate performance targets

These are proposed budgets to validate on a reference machine. Record hardware, OS, workload, database version, cache state, sample count and distribution before making claims.

| Measure | Target to investigate |
| --- | --- |
| Idle CPU and resident memory | Below 1% of one core and 50 MiB after indexing |
| Scrape duration | p95 under 100 ms while collecting |
| Local visibility | Within 15 seconds of a completed record under normal load. Measure sender and backend delays separately |
| Scale | Import 10 GiB of synthetic history and query one million events |
| Crash consistency | Zero missing acknowledged events or duplicate credits in the defined crash tests |

## Next release

The [v0.2 plan](v0.2.md) builds on this release with an embedded dashboard, capacity forecasts, read-only MCP tools, terminal integrations, execution analytics, opt-in traces and logs, and more providers. It separates core targets from follow-up work, experiments and longer-term ideas.
