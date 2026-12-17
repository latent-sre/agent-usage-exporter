# Changelog

## [0.2.0-rc.1](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.1) (private prerelease, 2026-12-17)

This release adds OpenCode to the existing Claude Code, Codex and Antigravity readers. It includes an optional dashboard, local subscription forecasts and comparisons against operator-supplied statements. Linux amd64 and arm64 archives and Docker images are available through the private release process. Apache-2.0 remains unchanged.

### Before upgrading

- Verify [all SHA-256 checksums](docs/release.md#unsigned-private-candidates) and compare the revision with the approved tag. This private candidate is unsigned. Dedicated release signing starts with v0.3.
- Back up the current binary, configuration and state. If you use historical accounting, stop all writers, drain hybrid queues and back up each ledger before [upgrading history](docs/history.md#upgrading-history) to schema and protocol 2. Upgrade peers together. Rolling back to v0.1 requires restoring the corresponding pre-upgrade stores.
- Keep one live writer per state directory. Check [readiness, fresh usage and both destinations](docs/preview.md#service-and-upgrade-checks) after restart.

### Collection and accounting

- Read [OpenCode SQLite](docs/preview.md#opencode-live-input) locally. Completed steps contribute once. Pending steps, inherited fork copies and restart recovery stay separate from fresh activity. [Historical import](docs/history.md#opencode-snapshots) supports SQLite, PostgreSQL and hybrid replay.
- Inspect [provider totals](docs/metrics.md#token-consumption) in Grafana panel 33 and JSON reports. Existing token labels stay unchanged. [Assignment previews](docs/history.md#report-time-assignments) preserve account boundaries. Correcting a quantity keeps disputed providers unknown.
- Capture [OpenCode Go](docs/preview.md#opencode-go-quota) balances from a supplied response and its observation time. Rolling, weekly and monthly readings expire independently. A failed configured feed affects readiness.

### Insights

- Enable the [embedded dashboard](docs/dashboard.md) explicitly for authenticated live or historical views. Review usage, workload filters, quota readings, downloads and missing coverage.
- Record bounded [subscription history](docs/forecast.md) per private profile. Inspect recent pace, sustainable consumption and conditional exhaustion estimates. Sparse or conflicting observations limit forecasts.
- Use [effective prices and scoped statements](docs/financial.md) to distinguish API estimates, payments, fees and credits. Missing scanner evidence, uncertain pricing and unfinished usage can withhold a comparison. An estimated difference does not establish realized savings.

Verification used synthetic data, including OpenCode 2.5.1 fixtures. Signed-in provider billing and forecast accuracy across real reset windows remain unverified. See the [published build and rollback checks](docs/qualification.md#private-v020-rc1-release).

## [0.1.0-rc.1](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.1.0-rc.1) (private prerelease, 2026-12-16)

Agent Usage Exporter reports coding agent usage locally and exports it to Prometheus, Grafana and OTLP collectors. Linux amd64 and arm64 are the initial binary and container targets.

This private v0.1.0 candidate uses an unsigned SHA-256 manifest. Follow the [verification instructions](docs/release.md#unsigned-private-candidates).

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
