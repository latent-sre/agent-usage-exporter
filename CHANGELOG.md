# Changelog

The [v0.2 preparation check](docs/release.md#prepare-the-v02-version) keeps the development version until the required sections are present. Starting with RC1, verify the signed manifest against the maintainer’s independently confirmed key. The [offline rehearsal](docs/release.md#offline-v02-rehearsal) uses only disposable keys. Tonic moves to 0.14.11. Rust 1.100.1 and Apache-2.0 are unchanged.

## Unreleased — v0.2
- Add [provider-specific rates and scoped statement comparisons](docs/financial.md), including an operator-confirmed retirement path for a missing input.

- Include explicit Codex routes in `ai_provider_tokens_total` and the renamed Grafana panel 33. Add JSON breakdowns by provider, model, billing method and account with [private assignment previews](docs/history.md#report-time-assignments).
- Add opt-in [OpenCode live collection](docs/preview.md#opencode-live-input) for one local SQLite database. Track completed assistant usage, exclude inherited fork messages and separate restart recovery from live activity.
- Preserve the existing token labels and show the [provider breakdown](docs/metrics.md#token-consumption) in its own Grafana panel. OpenCode 2.5.1 verification used synthetic records. Check quota and prices independently.
- [Upgrade history](docs/history.md#upgrading-history) to schema and protocol 2 before importing with v0.2. Back up all stores first. The v0.1 candidate refuses upgraded stores and rollback requires restoring those backups.
- [Import OpenCode history](docs/history.md#opencode-snapshots) from an explicitly selected database. Reconcile copies, in-place completions and operator revisions across all three stores. Live collection and history both reject blank or whitespace-only message IDs.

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
