# v0.1 release plan

**Planning status.** No implementation work has been verified. Check a box only when its user workflow works and the test evidence identifies the revision and environment. The order below lets us learn from a working example before building the remaining interfaces.

## 1. Prove the accounting model

- [ ] Build the [synthetic replay example](accounting.md) in a Rust test harness. Prove a naïve per-file sum fails. Compare adapter output against independent expected numbers.
- [ ] Support recursive Claude history, archived and forked Codex history, interactive and headless agy inputs, and explicit generic OTel mappings. Publish a per-version capability matrix and report unsupported shapes.
- [ ] Detect sources without modifying them. Implement a bounded incremental reader, safe incomplete-line handling, corrections, project aliases and attribution for available workload types.
- [ ] Produce trustworthy token classes, quality indicators, time-zone-aware reports and an explanation for every exclusion. Keep observed usage, estimated costs, actual expenditure and capacity separate.

## 2. Prove durability and portability

- [ ] Run one conformance suite against SQLite, PostgreSQL and hybrid. Include two machines sharing one account and two accounts on one machine.
- [ ] Pass the [outage and recovery scenarios](storage.md). Check for missing acknowledged events, duplicate retries and stalled queues after restarting each component.
- [ ] Demonstrate migration in both directions, offline catch-up, scope-aware deletion, consistent backups, scratch restoration and retention under disk pressure.
- [ ] Confirm old and new replicas cannot silently overwrite a correction or resurrect a deletion.

## 3. Make OpenTelemetry and Grafana usable in the first release

- [ ] Receive **and** export OTLP metrics over HTTP/protobuf and gRPC. Verify both directions with an OpenTelemetry Collector and Grafana Alloy. Scrape the Prometheus endpoint and check numerical results through queries.
- [ ] Exercise simultaneous writers, resets, missing intervals, repeated batches, out-of-order data, delta and cumulative streams, and exporter loop prevention.
- [ ] Check that importing prior months creates no live traffic spike. Disconnect one destination and prove the others continue within bounded resources.
- [ ] Ship Grafana provisioning examples, advisory alert rules and sample dashboards covering usage, costs, quota, efficiency and collection health. Verify first-run and stale-source behavior.
- [ ] Define opt-in trace and log processing interfaces. Ship each signal only after proving privacy and interoperability. Keep it disabled otherwise and document the coverage.

## 4. Complete the operator experience

- [ ] Implement [discovery, initialization, provider configuration preview and rollback](interfaces.md). Exercise with a pre-existing status line and managed settings.
- [ ] Deliver the CLI, JSON and CSV reports, scoped read-only API, OpenAPI description, configuration schema and useful diagnostics. Test malformed inputs and authorization failures.
- [ ] Integrate quota snapshots and resets where supported. Mark missing data explicitly. Include offline price tables, unknown-model coverage and model version attribution.
- [ ] Provide a synthetic demo and optional Compose environment. From a clean machine, discover data, import twice, explain totals, start collection and see a verified panel without any provider login.
- [ ] Pass the [privacy tests](../SECURITY.md) and independently check that demo mode never reads personal history.

## 5. Package and benchmark

- [ ] Deliver Linux amd64 and arm64 binaries and container images, user and system service examples, upgrade notes and recovery documentation. Exercise clean installations and upgrades on the advertised targets.
- [ ] Publish checksums, signed artifacts, a software bill of materials and dependency and license review. Record the public name, license, security contact and supported platforms before publication.
- [ ] Record results for each storage mode on specified hardware. Include cold starts, indexing, steady state, offline queues and concurrent scrapes.

### Candidate performance targets

These are proposed budgets to validate on a reference machine. Record hardware, OS, workload, database version, cache state, sample count and distribution before making claims.

| Measure | Target to investigate |
| --- | --- |
| Idle CPU and resident memory | Below 1% of one core and 50 MiB after indexing |
| Scrape duration | p95 under 100 ms while collecting |
| Local visibility | Within 15 seconds of a completed record under normal load. Measure sender and backend delays separately |
| Scale | Import 10 GiB of synthetic history and query one million events |
| Crash consistency | Zero missing acknowledged events or duplicate credits in the defined crash tests |

## Follow-up candidates

Prioritize from measured gaps and user demand. These items have no assigned release dates.

- **More ways to inspect data** — embedded web dashboard, terminal UI, status line integrations, MCP, shell widgets, CSV alternatives such as Parquet and FinOps reports.
- **Capacity planning** — quota forecasts with confidence intervals, exhaustion warnings, subscription comparisons, budgets, webhooks and anomaly detection. Keep automatic routing a separate decision.
- **Broader sources** — Gemini CLI, OpenCode, Copilot CLI, Cursor, Aider, Cline, Roo Code, Kiro and Pi. Explore local inference, GPU and energy metrics.
- **Team operations** — multi-tenant access control, hosted deployments, CI attribution and fleet packaging. Verify macOS and Windows before promising support.
- **Execution analysis** — safe tool timing, failure patterns, subagent fan-out, context compaction, approval wait time and version comparisons. Do not turn activity counts into individual performance scores.
