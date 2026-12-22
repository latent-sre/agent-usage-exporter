# Changelog

## [0.2.0-rc.3](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.3) (public prerelease, 2026-12-22)

### Changes since v0.2 RC2

- [Terminal status](docs/terminal.md) reads the authenticated local dashboard once. It shows quota, reset times and process-wide usage in Bash, Zsh, Starship, tmux and Waybar. Unavailable readings stay distinct from zero.
- [Usage alerts](examples/README.md#usage-notifications) cover low quota, high estimated cost and unusual token rates. A separate [statement budget](docs/financial.md#statement-budget-alerts) flags closed periods over the configured limit in reports and the Costs view.
- [Forecast calibration](docs/forecast.md#calibrate-early-warnings) scores early warnings and missed exhaustions against earlier completed windows. It reports support and uncertainty, with no estimate for an unsupported class.
- [Gemini CLI](docs/gemini.md) supports live token counters through an opt-in native mapping. Cache reads are included in input. Gemini history, quota and billing remain outside this mapping.
- [Claude Code sessions](docs/sessions.md) compare elapsed time, API wait and context by version, model and workload. The optional native activity mapping measures user and CLI seconds separately.
- [`recheck-history`](docs/history.md#compare-a-fresh-import) compares the stored scope with a fresh replay and reports which events and sources differ. Eligible local replays can be saved for review in a separate directory. Backup and restore also reject destinations inside the source ledger.
- [Codex counters](docs/history.md#rechecking-older-codex-ranges) retain evidence across gaps in both totals and component readings. Check older ledgers before trusting their totals. The [forecast reader](docs/forecast.md) requires named fields. Large [daily reports](docs/history.md#local-replay) enforce the group limit as each new group is introduced.
- [Codex thread spawns](docs/metrics.md#first-codex-response) can include a copy of the parent session header. The reader checks the parent and the child’s starting position before assigning usage. It discards inherited context and keeps the child’s own model, quota and token increments. Unsupported relationships remain excluded.
- [Claude history](docs/history.md) counts matching fragments of one request and message once. The latest fragment sets the day. Earlier times still matter when a statement boundary or rate change falls between fragments. Quantity disagreements remain excluded until corrected.
- The [embedded dashboard](docs/dashboard.md) reads `/api/v1/usage/live` to avoid a first-party filter collision. Existing clients can keep using `/api/v1/activity`. The routes require the same bearer. Sign-in now distinguishes denied access, connection failures and invalid responses.
- The System view separates token parsing from file and quota checks. Workload comparisons show incomplete quantities. The Subscriptions view withholds a projection when the recorded window or balance disagrees with the live reading.
- [Forecast scoring](docs/forecast.md#comparison) requires independent outcome evidence. Replay ignores malformed future observations with an unambiguous timestamp. The read-only preflight checks the recorder profile binding. [Private report checks](docs/financial.md) exercise exact arithmetic locally.
- The [provider matrix](docs/metrics.md#input-coverage) records tested versions, synthetic coverage and billing limits for OpenCode 2.5.1 and 2.6.3. A Go balance alone cannot identify fallback charges.
- The [SQLite history cache](docs/history.md#local-replay) reuses ordered counter evidence across active sessions and unrelated imports. Damaged optional cache entries fall back to the original reservations.

### Install and recover

Follow the [public download procedure](docs/release.md#public-v02-rc3-download) with the independently confirmed revision and manifest hash for this candidate. Public images use the separate `ghcr.io/latent-sre/agent-usage-exporter-public` package. The v0.2 manifest is unsigned. Dedicated signing starts with v0.3 RC1.

Stop writers and preserve the binary, settings, live checkpoints, forecast directory and historical ledger with their keys before switching. Upgrade shared history peers together. RC2 verification cannot validate merged Claude timestamps. To [reassess skipped Codex records and Claude conflicts](docs/history.md#reassessing-codex-subagents-after-rc2), replay the selected inputs into a separate empty ledger. Compare totals, gaps, account scope and corrections before adopting it. Keep the original for rollback. Never combine both totals. An existing live checkpoint will not retroactively credit earlier skipped rows.

Real provider entitlements, forecast calibration and actual invoice reconciliation still require separate evidence. Dashboard, quota capture and historical storage remain opt-in.

## [0.2.0-rc.2](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.2) (private prerelease, 2026-12-18)

This candidate includes the dashboard, forecast and operator fixes merged after v0.2 RC1. The exporter still runs as one binary. No dependencies, provider access, default settings or live metric names change.

### Changes since v0.2 RC1

- [Live activity](docs/dashboard.md#checking-collection-coverage) shows recorded provider routes, observed Codex builds, session starts and completed turns. Provider totals are already included in classified usage. File readers, native OTLP writers and quota feeds have separate health checks. An incomplete first scan stays unknown even when native collection is healthy.
- Historical reports show provider totals for the full authorized period. Models compares workload samples when detail is available. The dashboard explains missing and truncated detail.
- [Subscription forecasts](docs/forecast.md#comparison) withhold disputed balances, preserve independent periods after conflicting reset times and exclude mid-window refills from scoring. Forecast history shows support, exclusions, false warnings, missed exhaustions and timing errors.
- [Costs](docs/financial.md#reading-the-costs-view) separates statement payments from calculated differences. The full period can show a single difference, a range or the reasons a comparison was withheld. Filtering usage hides the comparison.

### Upgrade and rollback

- Verify the [approved revision, manifest and image](docs/qualification.md#private-v020-rc2-release) using the [installation checks](docs/release.md#unsigned-private-candidates). RC2 uses private unsigned SHA-256 verification. Dedicated signing begins with v0.3.
- [Rehearse the upgrade](examples/systemd/README.md#rehearse-an-upgrade-and-rollback) with the current and replacement binaries. Stop the writer before backing up its entire state directory, configuration and keys. Preserve the matching binary. Check readiness, fresh usage and telemetry delivery after restarting. Restore the matching backup for rollback.
- A v0.1 installation can upgrade directly. Historical stores still require the [v0.2 schema and protocol upgrade](docs/history.md#upgrading-history) with all writers stopped and hybrid queues drained. Existing v0.2 RC1 stores need no additional migration.
- Dashboard, quota capture, forecasting and pricing remain opt-in. Signed-in billing and forecast accuracy across real account windows remain unverified.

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
