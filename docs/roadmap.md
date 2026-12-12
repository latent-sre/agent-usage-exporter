# v0.1 release plan

**Build the exporter first.** The first usable result is a verified Grafana panel and an independently verified OTLP stream from a single host. Start with one provider and one output-token counter, then repeat the same checks for all three providers. Each step should produce something an operator can run.

This is a plan. Check boxes only after recording the tested revision, environment and observed results. The milestones set implementation order within v0.1. The first export can ship as a preview while the remaining release work continues.

## 1. Get one real measurement through both outputs

**Development progress.** The [local binary](preview.md) now has a [synthetic replay suite](../tests/live.rs) and a Forgejo workflow. Native Claude, Codex and agy readers share a checkpoint and output path. The [reader comparison](../trials/parser-comparison/README.md) includes Codex inheritance and interactive agy coverage. Real turn verification, the complete privacy suite and the release gates below remain open.

- [x] Verify synthetic file and protocol deltas. On 2026-12-12, Linux x86-64 with Rust 1.100.1, revision `74f8261` passed four process tests including a kill/restart, incomplete lines, duplicates, a failed HTTP sink and decoded OTLP/gRPC and HTTP points. The [disposable dashboard test](../examples/README.md) on that revision matched Claude +80, Codex +80 and agy +31 through Alloy 1.22.1, Prometheus 3.17.0, Grafana 13.4.0 and separate Collector 0.167.0 pipelines. Chromium displayed 80, 81 (one warm-up token) and 31. The first browser pass exposed absent push error series before the first failure.
- [ ] Start the Rust binary with our own incremental Claude reader, one explicitly selected read-only source and a synthetic fixture. Use a bounded reader, approved measurements and labels, local checkpoint state and a loopback scrape endpoint. Run the synthetic replay in CI from the first change. Establish a baseline before accepting live increments. Pass the [privacy checks](../SECURITY.md) with synthetic inputs before using real records.
- [ ] Follow the [first export walkthrough](telemetry.md) from a new Claude Code turn through the Prometheus scrape, Alloy, a backend query and a provisioned Grafana panel. Match its output-token delta against the source.
- [ ] Send the same normalized measurement to an independent OTLP receiver. Inspect the decoded points. Repeat with native OTLP input and the file reader enabled together. Show one increment per destination.
- [ ] Repeat the path for Codex and agy with their own input semantics. Evaluate Tokscale per provider under the [reader selection criteria](decisions.md) before committing to additional custom parsers. Use synthetic records in CI and verify each supported CLI locally with private data kept on the operator's machine. Record gaps in native signal support.

## 2. Make export reliable and diagnosable

- [ ] Implement the [first preview metrics](metrics.md) incrementally. Add token classes, independent reported totals, unclassified tokens, bounded quota bucket identity, sessions, turns and agent versions where verified. Publish feature support separately from enablement and collection health.
- [ ] Check idle activity versus reader failure and partial capability loss. Assert point delivery, rejections, retries, queue pressure and drops per destination. Test two buckets sharing one window, a total-only record and overlapping reasoning or cache subtotals. Surface unknown account, bucket and token semantics explicitly. Keep later metric families outside the first preview.
- [ ] Provide the minimum operator workflow for discovery, safe configuration, serving, source health and destination diagnostics. Start with read-only inputs. Exercise malformed data, missing files, a stale provider and unauthorized clients.
- [ ] Receive **and** export OTLP metrics over HTTP/protobuf and gRPC. Verify both directions with an OpenTelemetry Collector and Grafana Alloy. Scrape the Prometheus endpoint and check numerical results through queries.
- [ ] Exercise simultaneous writers, resets, missing intervals, repeated batches, out-of-order data, delta and cumulative streams, and exporter loop prevention.
- [ ] Check that importing prior months creates no live traffic spike. Disconnect one destination and prove the others continue within bounded resources.
- [ ] Verify restarts, cursor recovery, rotation, copied history, incomplete writes and source changes against known deltas. Confirm the first dashboard shows source freshness, export errors and missing measurements.
- [ ] Package a repeatable local example for the binary, Alloy or an OpenTelemetry Collector, Prometheus and Grafana. Measure source-to-panel delay and resource use under load. Repeat the proof from a clean installation.

**First milestone exit.** Complete sections 1 and 2 before expanding the product. Keep only the state needed for safe collection, replay suppression, bounded delivery and recovery on this path. Full database migrations, shared synchronization, cost reporting, a reporting API and the embedded UI are independent of the first export.

## 3. Expand from live measurements to historical accounting

- [ ] Build the [synthetic replay example](accounting.md) in a Rust test harness. Prove a naïve per-file sum fails. Compare adapter output against independent expected numbers.
- [ ] Support recursive Claude history, archived and forked Codex history, interactive and headless agy inputs, and explicit generic OTel mappings. Publish a per-version capability matrix and report unsupported shapes.
- [ ] Detect sources without modifying them. Implement a bounded incremental reader, safe incomplete-line handling, corrections, project aliases and attribution for available workload types.
- [ ] Produce trustworthy token classes, quality indicators, time-zone-aware reports and an explanation for every exclusion. Keep observed usage, estimated costs, actual expenditure and capacity separate.
- [ ] Prove [account attribution and correction rules](accounting.md) for multiple profiles, an account switch and unknown history. Reserve optional task associations and preview parser or pricing corrections before applying them.

## 4. Prove durability and portability across stores

- [ ] Run one conformance suite against SQLite, PostgreSQL and hybrid. Include two machines sharing one account and two accounts on one machine.
- [ ] Pass the [outage and recovery scenarios](storage.md). Check for missing acknowledged events, duplicate retries and stalled queues after restarting each component.
- [ ] Demonstrate migration in both directions, offline catch-up, scope-aware deletion, consistent backups, scratch restoration and retention under disk pressure.
- [ ] Confirm old and new replicas cannot silently overwrite a correction or resurrect a deletion.
- [ ] Version the [delivery contract](storage.md) independently of its transport. Exercise duplicate receipts and older peers before adding HTTPS delivery in v0.2.

## 5. Complete the operator experience

- [ ] Implement [discovery, initialization, provider configuration preview and rollback](interfaces.md). Exercise with a pre-existing status line and managed settings.
- [ ] Deliver the CLI, JSON and CSV reports, scoped read-only API, OpenAPI description, configuration schema and useful diagnostics. Test malformed inputs and authorization failures.
- [ ] Integrate quota snapshots and resets where supported. Mark missing data explicitly. Include offline price tables, unknown-model coverage and model version attribution.
- [ ] Provide a synthetic demo and optional Compose environment. From a clean machine, discover data, import twice, explain totals, start collection and see a verified panel without any provider login.
- [ ] Pass the [privacy tests](../SECURITY.md) and independently check that demo mode never reads personal history.
- [ ] Ship Grafana provisioning examples, advisory alert rules and sample dashboards covering usage, costs, quota, efficiency and collection health. Verify first-run and stale-source behavior.
- [ ] Define opt-in trace and log processing interfaces. Ship each signal only after proving privacy and interoperability. Keep it disabled otherwise and document the coverage.

## 6. Package, benchmark and qualify upgrades

- [ ] Run portable CI checks for formatting, linting, synthetic replays, storage conformance, OTLP interoperability, dependencies, licenses and release artifacts. Keep the same commands usable locally.
- [ ] Preview upgrades with old configuration, database, sync peer, dashboard and collector versions. Report incompatible schemas and unsupported combinations before writing changes.
- [ ] Deliver Linux amd64 and arm64 binaries and container images, user and system service examples, upgrade notes and recovery documentation. Verify [native and container parity](decisions.md) using the same binary per platform. Exercise clean installations and upgrades on the advertised targets.
- [ ] Publish checksums, signed artifacts, a software bill of materials and dependency and license review. Record the public name, license, security contact and supported platforms before publication.
- [ ] Record results for each storage mode on specified hardware. Include cold starts, indexing, steady state, offline queues and concurrent scrapes. Measure import time per GiB, bytes per million events, series count, query latency over a year, sync bandwidth and catch-up time after a week offline.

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
