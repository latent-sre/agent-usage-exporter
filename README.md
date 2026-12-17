# Agent Usage Exporter

A local-first Rust application for understanding what AI coding agents consume, how much subscription capacity remains, and how reliable those numbers are.

**[Download the private v0.1.0-rc.1 prerelease](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.1.0-rc.1).** See the [changelog](CHANGELOG.md). [Build and run the local exporter](docs/preview.md) with synthetic Claude Code, Codex and Antigravity CLI JSONL. The binary serves Prometheus and sends OTLP over HTTP/protobuf and gRPC. Both transports accept authenticated Claude sums, Codex histograms or explicit GenAI counter mappings. Try the [private history preview](docs/history.md) for offline imports, reports and shared storage tests. Use the [disposable stack](examples/README.md) to check the live Grafana panel. See [qualification results](docs/qualification.md) for synthetic coverage, installed CLI checks and limitations. The [roadmap](docs/roadmap.md) tracks deferred release gates. The repository and candidate builds remain private.

Build from source with `cargo build --locked --release`. Run `target/release/agent-usage-exporter demo` for a login-free first run. Private Linux packages also provide `ai-exporter` as a relative link to the same executable. Keep both names together for existing service definitions and status lines. The [synthetic month](examples/README.md#try-the-synthetic-month) also supports a retained private dataset for reports and a live dashboard.

See [private release verification and installation](docs/release.md) for Linux archives, Docker images, SBOMs and upgrade guidance. Private v0.1.0 candidates use unsigned checksums. Signing starts at `v0.2.0-rc.1`.

To [find supported session directories](docs/preview.md#find-and-select-session-directories), run `agent-usage-exporter discover --defaults`. Select only the agents you want with `init --watch`. The exporter never enables an input just because it found one.

**Developing v0.2.** Source builds also support an explicitly selected [OpenCode SQLite database](docs/preview.md#opencode-live-input). Try the [synthetic OpenCode and Codex comparison](examples/README.md#opencode-and-codex) without connecting an account. RC1 still covers the three original clients.

## First milestone — see real usage in Grafana

Start with one machine and one new turn in each of Claude Code, Codex and Antigravity CLI (`agy`). Verify the token deltas at the source, the exporter and the backend. Show the results by agent and model alongside collection freshness. An operator should be able to tell when a CLI is idle, unavailable or sending data we cannot interpret.

```text
Local usage records ──┐                          ┌─ /metrics → Alloy → Prometheus → Grafana
                      ├─ filter → normalize ─────┤
OTLP metrics ─────────┘                          └─ OTLP → independent collector
```

The [first export walkthrough](docs/telemetry.md) starts with a single counter and follows it through both outputs. It uses private local checkpoints and works without a shared database. Historical reporting is a separate opt-in workflow with three storage modes.

## What should I be able to do?

- **On a laptop**, import existing Claude Code, Codex and Antigravity CLI (`agy`) history and inspect usage offline with one binary.
- **Across machines**, see one account's remaining quota, even when the same account is in use on several computers. Keep collecting while disconnected.
- **In Grafana**, watch live activity and investigate a spike without exporting prompts, commands or source code. Compare a monthly estimate with actual payments.
- **As a contributor**, add a provider once and exercise it against the same accounting tests in all three storage modes.

## One Rust binary, two ways to run it

Use the native executable on the machine running the CLIs, or run the same executable in a Docker image. One exporter can collect all three agents, expose Prometheus metrics and receive or send OTLP. The [packaging plan](docs/decisions.md) describes file access, network boundaries and how to test both distributions. Grafana, Prometheus, Alloy and an optional shared PostgreSQL server run separately.

Try the [optional embedded dashboard](docs/dashboard.md) for private history, live counters and subscription meters in a development build.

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
| How will we forecast capacity and integrate with other tools? | [v0.2 insights and integrations](docs/v0.2.md) |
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
