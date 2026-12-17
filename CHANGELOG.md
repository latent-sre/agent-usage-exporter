# Changelog

## 0.2.0-rc.1 — preparation, unreleased

- Require a signed manifest and rehearse the [clean consumer workflow](docs/release.md#offline-v02-rehearsal) with disposable trust data.
- Refresh the compatible Tonic packages to 0.14.11. Retain the Rust 1.100.1 pin and Apache-2.0 license.

The proposed candidate also includes [history replay](https://github.com/latent-sre/agent-usage-exporter/pull/23), [Go quota capture](https://github.com/latent-sre/agent-usage-exporter/pull/24), [restart checks](https://github.com/latent-sre/agent-usage-exporter/pull/25), [service attribution](https://github.com/latent-sre/agent-usage-exporter/pull/26), an [embedded dashboard](https://github.com/latent-sre/agent-usage-exporter/pull/27), [subscription forecasts](https://github.com/latent-sre/agent-usage-exporter/pull/28) and [statement comparisons](https://github.com/latent-sre/agent-usage-exporter/pull/29). Review and merge these sections before the candidate version. For the combined candidate, stop every history peer, verify backups and run `upgrade-history --apply` on each store before restarting. The old candidate refuses schema and protocol 2. Restore the earlier backups and reconcile later writes to roll back. See the [combined rehearsal](docs/qualification.md#v02-combined-rehearsal).

### OpenCode reader development notes

The following entries record the reader milestones in order. The candidate scope above includes the later quota and cost work.

- Add opt-in [OpenCode live collection](docs/preview.md#opencode-live-input) for one local SQLite database. Track completed assistant usage, exclude inherited fork messages and separate restart recovery from live activity.
- Preserve the existing token labels and show the [provider breakdown](docs/metrics.md#token-consumption) in its own Grafana panel. OpenCode 2.5.1 verification used synthetic records. OpenCode quota, costs and history imports remain open.

## [0.1.0-rc.1](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.1.0-rc.1) (private prerelease, 2026-12-16)

Agent Usage Exporter reports coding agent usage locally and exports it to Prometheus, Grafana and OTLP collectors. Linux amd64 and arm64 are the initial binary and container targets.

This private v0.1.0 candidate uses an unsigned SHA-256 manifest. Follow the [verification instructions](docs/release.md#unsigned-v010-candidates). Release signing starts at `v0.2.0-rc.1`.

### Included

- Incremental Claude Code, Codex and Antigravity CLI readers with private checkpoints, duplicate suppression and separate recovery counters.
- Prometheus exposition, cumulative OTLP metrics over HTTP/protobuf and gRPC, and optional native metrics receivers. Choose one live source per producer and measure.
- Opt-in passive quota readings with freshness, availability and reset times. Missing balances remain unknown.
- Local SQLite history, PostgreSQL and hybrid delivery, scoped reports, offline price estimates and a synthetic demo. See [first use](docs/preview.md) and [history](docs/history.md).
- [Grafana provisioning, Compose lab and alert examples](examples/README.md) and [systemd templates](examples/systemd/README.md).

### Accounting safeguards

- Codex excludes unresolved forks and cancels first-response inference after unknown oversized rows. [History reconciliation](docs/history.md) checks adjoining cache and reasoning counts, including across independent replicas.
- Dated appends must follow startup at subsecond precision. Account switch bounds require whole seconds. Antigravity drops a previous reset when a reported balance omits both reset fields.

### Installation change

[Discovery](docs/preview.md#find-and-select-session-directories) can preview readable session directories. Choose agents explicitly with `init --watch` or add one to an existing profile with `configure --watch`. Existing profiles need no edits.

The executable is now `agent-usage-exporter`. Linux archives and images include `ai-exporter` as a relative link for existing installations. Extract the whole archive. For Cargo builds or single-file installs, update the command or install the new executable at the previous path. Keep existing state and profile locations.

### Compatibility and limits

- Earlier [installed CLI checks](docs/qualification.md#installed-cli-checks) covered Claude Code 2.1.346, Codex 0.177.4 and Antigravity CLI 1.5.30 in specific modes. See [input coverage](docs/metrics.md#input-coverage) for gaps. These observations do not certify other versions or every field.
- Existing records at first startup establish a live baseline. Use the history importer for past usage. Ambiguous records can reduce coverage. Quota can expire while token monitoring is healthy.
- Estimates depend on the configured price table. They cannot establish actual bills or account ownership. OpenCode remains an isolated v0.2 trial.
- Keep the previous executable, configuration and a consistent state backup before upgrading. Use one writer per state directory. Check [upgrade and rollback](docs/preview.md#service-and-upgrade-checks) before restarting. No new checkpoint or database schema is required by the RC1 packaging changes.
