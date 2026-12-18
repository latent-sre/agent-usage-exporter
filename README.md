# Agent Usage Exporter

Run one Rust binary on Linux to monitor Claude Code, Codex, Antigravity CLI (`agy`) and OpenCode. Use live counters for new activity and a separate historical ledger for imports, corrections and cost reports. The exporter runs locally and does not require a provider login.

## Start with the private release

The source tree targets **0.2.0-rc.2**. See the [changes since RC1](CHANGELOG.md) and the [version preparation procedure](docs/release.md#prepare-the-v02-version). Download only a published candidate with its own verified release record.

[Download v0.2.0-rc.1](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.1) for Linux amd64 or arm64. [Verify the manifest and release revision](docs/release.md#unsigned-private-candidates) before extraction. Private v0.1 and v0.2 candidates use unsigned SHA-256 checksums. Dedicated signing starts with v0.3. Keep the included notices and the `ai-exporter` compatibility link with the executable.

With the verified executable on your PATH, try the [synthetic month](examples/README.md#try-the-synthetic-month) without accessing your sessions.

```sh
agent-usage-exporter --version
agent-usage-exporter demo
```

Check the version and compare the [expected demo totals](examples/README.md#try-the-synthetic-month). Alternatively, build from the repository root with `cargo build --locked --release` and use `target/release/agent-usage-exporter`.

**Upgrading an existing installation?** [Rehearse a checkpoint upgrade and rollback](examples/systemd/README.md#rehearse-an-upgrade-and-rollback) first. Historical stores require a separate [schema and protocol upgrade](docs/history.md#upgrading-history). Back up each ledger before changing it. See the [changelog](CHANGELOG.md) and [published build checks](docs/qualification.md#private-v020-rc1-release).

## Choose what to collect

| Goal | First step |
| --- | --- |
| Find local JSONL inputs | [Preview session directories](docs/preview.md#find-and-select-session-directories) with `agent-usage-exporter discover --defaults`. Explicitly select the readers you want. |
| Include OpenCode | Select one [local SQLite database](docs/preview.md#opencode-live-input). Try the [synthetic comparison with Codex](examples/README.md#opencode-and-codex) first. The [Go quota feed](docs/preview.md#opencode-go-quota) is optional. |
| Check a past period | [Import and report usage](docs/history.md), including [OpenCode snapshots](docs/history.md#opencode-snapshots). A replay cannot increase live counters. |
| Inspect activity and costs | Start the authenticated [embedded dashboard](docs/dashboard.md) for live activity or historical reports. [Statement comparisons](docs/financial.md) require matching scope, coverage and pricing. |
| Estimate when capacity will run out | Enable [local forecasts](docs/forecast.md) for a private profile with a quota source. Observed balances, estimates and unknowns are separate. |

## First milestone — see real usage in Grafana

Start with one machine and one new turn in each of Claude Code, Codex and Antigravity CLI (`agy`). Verify the token deltas at the source, the exporter and the backend. Show the results by agent and model alongside collection freshness. An operator should be able to tell when a CLI is idle, unavailable or sending data we cannot interpret.

```text
Local usage records ──┐                          ┌─ /metrics → Alloy → Prometheus → Grafana
                      ├─ filter → normalize ─────┤
OTLP metrics ─────────┘                          └─ OTLP → independent collector
```

The [first export walkthrough](docs/telemetry.md) starts with a single counter and follows it through both outputs. It uses private local checkpoints and works without a shared database. Historical reporting is a separate opt-in workflow with three storage modes.

## What should I be able to do?

- **On a laptop**, import history from all four supported agents and inspect usage offline with one binary.
- **Across machines**, use hybrid delivery to collect offline and sync a shared account’s history. Keep subscription forecasts local to one isolated profile.
- **In Grafana**, watch live activity and investigate a spike without exporting prompts, commands or source code. Compare a monthly estimate with recorded payments in the historical dashboard.
- **As a contributor**, add a provider once and exercise it against the same accounting tests in all three storage modes.

## One Rust binary, two ways to run it

Use the native executable on the machine running the CLIs, or run the same executable in a Docker image. One exporter can collect all four agents, expose Prometheus metrics and receive or send OTLP. The [packaging plan](docs/decisions.md) describes file access, network boundaries and how to test both distributions. Grafana, Prometheus, Alloy and an optional shared PostgreSQL server run separately.

The [disposable stack](examples/README.md) checks the Grafana panel and decoded OTLP over HTTP and gRPC. The [optional embedded dashboard](docs/dashboard.md) also works without that stack.

## Choose a storage mode

| Mode | Where the records live | What happens while disconnected |
| --- | --- | --- |
| SQLite | One local file per installation | Local history and reports continue offline |
| PostgreSQL | One shared database with direct writers | Durable ingestion pauses. Retained source files can be replayed. Live observations may be missed |
| Hybrid | Local SQLite plus a shared PostgreSQL history | A local queue holds committed changes until delivery resumes, within a configured revision limit |

OpenTelemetry metrics travel in **both directions** from the first milestone. A live measure uses one source at a time. The historical ledger counts identifiable requests separately so an import cannot inflate today's chart.

## Start here

| Question | Document |
| --- | --- |
| How can I reproduce the first Rust tests? | [Dependency trial](trials/compatibility/README.md) |
| What ships first and how will we prove it? | [v0.1 release plan](docs/roadmap.md) |
| Which v0.2 features have been verified and what remains open? | [v0.2 insights and integrations](docs/v0.2.md) |
| What will the installation, commands and reports look like? | [User workflows and interfaces](docs/interfaces.md) |
| How do we avoid counting a request twice? | [Accounting and provider contracts](docs/accounting.md) |
| What survives a crash, outage or migration? | [Storage and recovery](docs/storage.md) |
| What does each metric measure, and what labels are allowed? | [Metrics catalog](docs/metrics.md) |
| How will OTel, Prometheus and Grafana fit together? | [Telemetry and dashboards](docs/telemetry.md) |
| What data can leave the machine? | [Privacy and security](SECURITY.md) |
| Which designs have we compared? | [Research and open decisions](docs/decisions.md) |
| How can I help? | [Contributing](CONTRIBUTING.md) |

## License

Agent Usage Exporter is licensed under the [Apache License, Version 2.0](LICENSE). Dependencies retain their own licenses. See the [contribution policy](CONTRIBUTING.md#license) before submitting changes.
