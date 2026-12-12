# Design choices and research

The working repository name is `agent-usage-exporter`. The proposed implementation is a standalone Rust project, independent of any private infrastructure repository. Fleet-specific credentials, hostnames, dashboards and deployment configuration belong to operators. The upstream project should ship portable examples.

## What would make this useful?

An individual developer needs to recover past activity and understand remaining capacity without starting a monitoring stack. A team using several machines needs to share usage history without sharing conversations. An operator needs to diagnose broken collectors and tell real activity from delayed imports.

The agreed direction is Rust, first-release OpenTelemetry support, Claude Code, Codex, Antigravity CLI, Prometheus and Grafana, with SQLite, PostgreSQL or both. The detailed interfaces and performance targets are proposals. Team-wide comparisons, forecasting, agent routing and the usefulness of a bundled dashboard still need user trials.

## Implementation order and boundaries

Build one working export path before generalizing the application. Start with a read-only Claude Code source because the synthetic repeated-request case gives a precise expected delta. Add Codex and agy against that same output contract. The [walkthrough](telemetry.md) defines the proof. Run any parser comparisons against that example as part of implementation.

The key trade-off is time to first useful data versus complete historical coverage. A live exporter can prove the current interval with bounded local state. A reliable lifetime report needs the [accounting](accounting.md) and [storage](storage.md) work later in v0.1. Label coverage in every preview. Avoid making the user install a shared database, sign in to another service or change inference paths just to see a chart.

Keep the application focused on observation. Exclude inference proxying, automatic account switching, terminating agents, employee rankings, training on user data, arbitrary remote execution and replacement of general-purpose collectors. No mandatory cloud account or raw conversation retention.

## What prompted the design?

A read-only feasibility check found repeated Claude records in distinct sessions with matching identifiers, timestamps and usage. Some within-file updates changed counts. Codex stored running totals and archived sessions separately. Antigravity records had cache-read counts above the reported input field. These observations motivate tests, and cannot establish universal provider behavior. No private records are part of this repository.

A subsequent metadata check found no obvious account field in the Claude and agy usage rows examined. Codex session metadata contained a creator identifier, which alone does not establish the payer. The sample also included a weekly primary quota and temporary utilization dips within a reset window. Capture these as synthetic cases and record support separately for discovery, token classes, model, identity, quota, tools, subagents, native signals and historical recovery by CLI version.

Use the [accounting example](accounting.md) to test historical corrections after live export works. Record formats and quota features vary by version. A previous [Codex fork accounting report](https://github.com/ccusage/ccusage/issues/897) offers another useful reproduction pattern.

## Reader selection

**Recommended sequence.** Build our own incremental Claude path first. Own the cursor, durable request identity, corrections, privacy filter and export lifecycle regardless of who supplies each parser. Keep the [synthetic comparison](../trials/parser-comparison/README.md) repeatable and retain a single live writer per source.

1. Start with one append-only Claude stream. Turn the trial reader into a bounded, restart-safe adapter before it touches real history. Verify truncation, incomplete lines, copied sessions, downward revisions and missing identity. The control's largest-seen count rule is limited to the synthetic fixture.
2. Evaluate Tokscale Core separately for Codex and agy as we add them. Try its per-file API first where fork handling or decoding SQLite generation records would otherwise require another custom reader. Compare on the same inputs in isolation. Never send both results into the same live total.
3. Keep the native Claude reader if it remains accurate and inexpensive. Adopt a Tokscale adapter for a specific provider when it passes the same accuracy, privacy, recovery and resource checks and reduces maintenance or provides better coverage. Switch at a verified baseline and retain the previous reader until a replay proves rollback. There is no scheduled wholesale migration.

On a synthetic Claude append the native reader read about 16 KiB and the Tokscale per-file wrapper read about 32 MiB. The wrapper used less peak memory. Both recognized a copied request. The benchmark gives no performance ranking for Codex or agy.

### Alternatives and open questions

| Project | What it makes possible | Question to resolve |
| --- | --- | --- |
| [VCT Core](https://docs.rs/vct-core/latest/vct_core/) | Usage-only parsing of all three initial provider formats passed the synthetic trial | The tested aggregate double-counted a cross-session copy. Can verified per-request identity be recovered before aggregation? |
| [Tokscale](https://github.com/junhoyeo/tokscale) | Rust parsing across many tools, including local Antigravity CLI databases | Can its library parse incremental input with a stable, compatible license and no unexpected egress? |
| [ai-token-exporter](https://github.com/jimyag/ai-token-exporter) | One Prometheus scrape for multiple providers with compact labels | How do snapshot gauges behave after files disappear or nested sessions move? |
| [token-exporter](https://github.com/xavier-niu/token-exporter) | Persistent offsets, pricing and project attribution | Can the same workflow avoid project names in exported labels? |
| [Token Ledger](https://github.com/DiamondNit3/token-ledger) | Reproducible cost calculations and source evidence | What minimum evidence permits a user to audit a correction privately? |
| [Quotum](https://github.com/padurets/Quotum) and [Quota Desk](https://github.com/isanchez-aguilar/quota-desk) | Shared capacity displays and local quota inspection | How should a dashboard explain different reset rules and stale observations? |

Test reusable parsers on the same fixtures as a minimal native reader. Compare coverage, licensing, memory, maintenance burden and accuracy. A wrapper is worth trying for an independent comparison. The product needs its own durable accounting and privacy boundaries whichever reader wins.

## Implementation sketch

Start with one binary and logical modules for discovery, adapters, normalization, accounting, storage, telemetry, API and CLI. Extract separate crates only where a real interface warrants independent tests or reuse. Build a provider adapter once and reuse the accounting path across every deployment.

### Dependency decisions

Use the [locked Rust trial](../trials/compatibility/README.md) as the starting point. Keep the application graph small by adding dependencies to the executable only as their features are implemented.

| Stage | Selection | Boundary |
| --- | --- | --- |
| v0.1 core | Rust 2024, Tokio, Axum, Tower, Clap, Serde, serde_json, TOML, thiserror, tracing, tracing-subscriber and walkdir | Keep blocking reads off runtime workers. Add tower-http or anyhow only for a specific use |
| v0.1 metrics | Official OpenTelemetry Rust SDK with a Prometheus registry and OTLP exporters | One normalized instrument feeds all outputs. Preserve incoming aggregates without inventing individual observations |
| v0.1 OTLP receiver | Official opentelemetry-proto service and message types with Tonic, Prost and Axum | Own input limits, privacy and duplicate handling. Keep a separate receiver test for each transport |
| v0.1 readers | Native Claude first, Tokscale per-file adapters under evaluation for Codex and agy | Keep VCT as an independent reference. Its SQLite dependency conflicts with Tokscale in one Cargo graph |
| v0.1 storage | SQLx with SQLite and PostgreSQL | Share a single native SQLite binding with the parser. Recheck the feature graph on upgrades. Implement shared storage after the first export |
| Later v0.1 | Assess chrono and chrono-tz, rust_decimal, CSV and utoipa when implementing reports and API documentation | Outside the current compatibility build |
| v0.2 candidates | Reuse the HTTP stack for sync. Evaluate rmcp for MCP, rust-embed for the UI and separate OTel trace and log features | Test these extensions independently. Do not add them to the first exporter by default |

Prefer incremental polling initially. Prioritize active inputs, check recently closed files less often and reconcile archives separately. Measure the latency and I/O trade-off. Evaluate filesystem notifications only if benchmarks expose a latency or I/O problem. Use bounded work per source and fair scheduling so one large archive cannot starve live collection.

## Packaging plan

Build one Rust executable per operating system and architecture. Use the **same release artifact** for the native download and the corresponding image. One service process hosts the enabled agent readers, normalization, metrics endpoints, OTLP client and receiver, and local state. Invoke the same executable for one-shot CLI commands. The later embedded dashboard should ship with the binary. SQLite runs in process. A configured PostgreSQL server, Alloy, Prometheus, Grafana and other OTLP destinations remain independent. Do not bundle a monitoring stack into the exporter image.

| Installation | Best fit | Access and operation |
| --- | --- | --- |
| Native binary, foreground or systemd user service | CLI sessions on the same machine | Start as the user with access to the selected usage files. Keep checkpoints private and listeners on loopback. Configure explicit paths for optional CLI helpers because a service may have a different environment |
| Docker image with passive readers | Existing container-managed host | Use an unprivileged user with access to narrowly scoped [read-only bind mounts](https://docs.docker.com/engine/storage/bind-mounts/) and a separate persistent writable state volume. Verify the mounts and their subdirectories are read-only. Never mount the whole home directory, credential stores or the Docker socket |
| Same image receiving OTLP only | Applications already sending metrics | Omit transcript mounts. Accept only explicitly configured inputs. No passive history, file-based usage or local quota commands are implied |

For the first real CLI trial use the native user service. A container can read mounted records but does not inherit the host's installed CLIs or authenticated session. Mark any missing helper unavailable. Use a supported host-side integration if live quotas are needed. Keep only one active reader for a given source and a single owner for each checkpoint directory.

A container's loopback is local to its own network namespace. Select an explicit reachable bind for a private container network. If a host process must reach a published port, restrict [host publishing](https://docs.docker.com/engine/network/port-publishing/) to loopback and verify reachability and isolation. Apply the [remote endpoint protections](../SECURITY.md) wherever the listener crosses a trust boundary.

For each Linux target, check the executable digest in the image against the native release. Replay identical synthetic inputs and compare normalized metrics, including a restart with retained state, a missing helper and a failed destination. Verify the OTLP-only image operates with no provider mounts. Ship Compose as an optional demonstration of the surrounding services.

## Decisions still open

| Decision | Recommendation | What could change it |
| --- | --- | --- |
| Public identity and license | Keep this repo private during design. Check package names and third-party licenses before publishing | Owner chooses the public name, license and distribution policy. [AgentMeter](https://github.com/LyleMi/AgentMeter) already names a related project |
| Safe correlation across machines | Require explicit shared account scope, test stable opaque identities and deletion on reconnect | If a safe cross-host match cannot be demonstrated, keep reports scoped and disclose overlap |
| Native telemetry coverage | Require OTLP metrics input and output in v0.1. Keep log and trace handling off pending privacy tests | Qualify opt-in traces and logs for v0.2 through privacy and interoperability tests |
| Historical dashboards in standalone mode | Support local CLI and read-only API first | Test the planned v0.2 embedded UI against the same offline reports and scoped API |
| Additional platforms | Qualify Linux amd64 and arm64 first | Verified cross-platform discovery and packaging can qualify macOS and Windows |

Track implementation in the [v0.1 release plan](roadmap.md) and the [v0.2 proposal](v0.2.md). An unchecked item is a goal and provides no evidence of support.
