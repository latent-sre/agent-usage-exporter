# Agent Usage Exporter

A proposed local-first Rust application for understanding what AI coding agents consume, how much subscription capacity remains, and how reliable those numbers are.

**Status — design stage.** This repository contains the v0.1 specification and the proposed v0.2 roadmap. There is no executable, container image or dashboard yet. Commands, settings, endpoints and metric names below are proposed interfaces. The project is private while the owner decides on licensing and a public name.

## What should I be able to do?

- **On a laptop**, import existing Claude Code, Codex and Antigravity CLI (`agy`) history and inspect usage offline with one binary.
- **Across machines**, see one account's remaining quota, even when the same account is in use on several computers. Keep collecting while disconnected.
- **In Grafana**, watch live activity and investigate a spike without exporting prompts, commands or source code. Compare a monthly estimate with actual payments.
- **As a contributor**, add a provider once and exercise it against the same accounting tests in all three storage modes.

## Choose a deployment

| Mode | Where the records live | What happens while disconnected |
| --- | --- | --- |
| SQLite | One local file per installation | Local history and reports continue offline |
| PostgreSQL | One shared database with direct writers | Durable ingestion pauses. Retained source files can be replayed. Live observations may be missed |
| Hybrid | Local SQLite plus a shared PostgreSQL history | A local queue holds committed changes until delivery resumes, within a configured disk budget |

OpenTelemetry metrics travel in **both directions** from the first release. Native CLI telemetry and passive file readers can operate together. Both feed the same privacy controls. A report counts each verified request once, even if an import, a live metric and a copied session all describe it.

```text
CLI records ──┐
Quota data ───┼─→ filter → normalize ──┬─→ accounting → SQLite, PostgreSQL or both → CLI and API
OTLP metrics ─┘                        └─→ live metrics → Prometheus scrape or OTLP
                                                               ↓
                                                     time series store → Grafana
```

## Start here

| Question | Document |
| --- | --- |
| What ships first and how will we prove it? | [v0.1 release plan](docs/roadmap.md) |
| How will we forecast capacity and integrate with other tools? | [v0.2 insights and integrations](docs/v0.2.md) |
| What will the installation, commands and reports look like? | [User workflows and interfaces](docs/interfaces.md) |
| How do we avoid counting a request twice? | [Accounting and provider contracts](docs/accounting.md) |
| What survives a crash, outage or migration? | [Storage and recovery](docs/storage.md) |
| How will OTel, Prometheus and Grafana fit together? | [Telemetry and dashboards](docs/telemetry.md) |
| What data can leave the machine? | [Privacy and security](SECURITY.md) |
| Which designs have we compared? | [Research and open decisions](docs/decisions.md) |
| How can I help? | [Contributing](CONTRIBUTING.md) |

A good first test is to import the same synthetic session twice while replaying its OTLP counters. The report should still show one request. The live chart should show no traffic from the historical import. The user should be able to explain the difference.
