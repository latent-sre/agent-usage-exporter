# Design choices and research

The working repository name is `agent-usage-exporter`. The proposed implementation is a standalone Rust project, independent of any private infrastructure repository. Fleet-specific credentials, hostnames, dashboards and deployment configuration belong to operators. The upstream project should ship portable examples.

## What would make this useful?

An individual developer needs to recover past activity and understand remaining capacity without starting a monitoring stack. A team using several machines needs to share usage history without sharing conversations. An operator needs to diagnose broken collectors and tell real activity from delayed imports.

The agreed direction is Rust, first-release OpenTelemetry support, Claude Code, Codex, Antigravity CLI, Prometheus and Grafana, with SQLite, PostgreSQL or both. The detailed interfaces and performance targets are proposals. Team-wide comparisons, forecasting, agent routing and the usefulness of a bundled dashboard still need user trials.

## What prompted the design?

A read-only feasibility check found repeated Claude records in distinct sessions with matching identifiers, timestamps and usage. Some within-file updates changed counts. Codex stored running totals and archived sessions separately. Antigravity records had cache-read counts above the reported input field. These observations motivate tests, and cannot establish universal provider behavior. No private records are part of this repository.

Start with the [accounting example](accounting.md) and turn each finding into an independent synthetic case. Record formats and quota features vary by version. A previous [Codex fork accounting report](https://github.com/ccusage/ccusage/issues/897) offers another useful reproduction pattern.

## Alternatives to investigate before implementing parsers

| Project | What it makes possible | Question to resolve |
| --- | --- | --- |
| [Tokscale](https://github.com/junhoyeo/tokscale) | Rust parsing across many tools, including local Antigravity CLI databases | Can its library parse incremental input with a stable, compatible license and no unexpected egress? |
| [ai-token-exporter](https://github.com/jimyag/ai-token-exporter) | One Prometheus scrape for multiple providers with compact labels | How do snapshot gauges behave after files disappear or nested sessions move? |
| [token-exporter](https://github.com/xavier-niu/token-exporter) | Persistent offsets, pricing and project attribution | Can the same workflow avoid project names in exported labels? |
| [Token Ledger](https://github.com/DiamondNit3/token-ledger) | Reproducible cost calculations and source evidence | What minimum evidence permits a user to audit a correction privately? |
| [Quotum](https://github.com/padurets/Quotum) and [Quota Desk](https://github.com/isanchez-aguilar/quota-desk) | Shared capacity displays and local quota inspection | How should a dashboard explain different reset rules and stale observations? |

Test reusable parsers on the same fixtures as a minimal native reader. Compare coverage, licensing, memory, maintenance burden and accuracy. A wrapper is worth trying for an independent comparison. The product needs its own durable accounting and privacy boundaries whichever reader wins.

## Implementation sketch

Start with one binary and logical modules for discovery, adapters, normalization, accounting, storage, telemetry, API and CLI. Extract separate crates only where a real interface warrants independent tests or reuse. Build a provider adapter once and reuse the accounting path across every deployment.

Evaluate Serde for typed records, rusqlite for local state, a PostgreSQL driver with verified TLS, Tokio and Axum for asynchronous I/O, clap for commands, a Prometheus encoder and the OpenTelemetry Rust ecosystem for OTLP. Compare maintenance, supported Rust versions, dependency footprint and platform builds before pinning. Do not assume that an exporter SDK implements a receiver.

Prefer incremental polling initially. Evaluate filesystem notifications only if benchmarks expose a latency or I/O problem. Use bounded work per source and fair scheduling so one large archive cannot starve live collection.

## Decisions still open

| Decision | Recommendation | What could change it |
| --- | --- | --- |
| Public identity and license | Keep this repo private during design. Check package names and third-party licenses before publishing | Owner chooses the public name, license and distribution policy. [AgentMeter](https://github.com/LyleMi/AgentMeter) already names a related project |
| Safe correlation across machines | Require explicit shared account scope, test stable opaque identities and deletion on reconnect | If a safe cross-host match cannot be demonstrated, keep reports scoped and disclose overlap |
| Native telemetry coverage | Require OTLP metrics input and output in v0.1. Keep log and trace handling off pending privacy tests | Qualify opt-in traces and logs for v0.2 through privacy and interoperability tests |
| Historical dashboards in standalone mode | Support local CLI and read-only API first | Test the planned v0.2 embedded UI against the same offline reports and scoped API |
| Packaging | Test Linux binaries, containers and service examples first | Verified cross-platform discovery and packaging can qualify macOS and Windows |

Track implementation in the [v0.1 release plan](roadmap.md) and the [v0.2 proposal](v0.2.md). An unchecked item is a goal and provides no evidence of support.
