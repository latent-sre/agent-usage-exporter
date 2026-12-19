# User workflows and interfaces

See the [working preview CLI](preview.md) and [historical commands](history.md) for current flags. The interfaces below are **proposed contracts** for implementation and review. The examples are synthetic and have not been executed.

## First preview — export a measurement

Start with the smallest command set. `discover` should identify a readable CLI source, `doctor` should check the selected source and destinations, and `serve` should start the exporter with an explicit configuration. Follow the [first export walkthrough](telemetry.md) to verify the scrape and the independent OTLP output. The synthetic trial should work offline without a provider login, shared database or reporting API.

The workflows below describe the broader release.

## Try it without a provider account

```sh
ai-exporter demo
```

Expect a disposable synthetic dataset covering 30 days, multiple models, two machines, one shared quota, a reset, a retry and a delayed sync. The demo must ignore real provider directories and use separate state. An optional Compose example should include Prometheus and Grafana with a PostgreSQL profile.

## Inspect this machine

```sh
ai-exporter discover
ai-exporter scan --format json
ai-exporter init
ai-exporter import --since 2026-01-01
ai-exporter verify
ai-exporter report --today
ai-exporter explain usage --today
```

Discovery should show installed versions, source availability and capabilities without changing provider settings. A one-shot scan should work without a daemon. Initialization previews private configuration and defaults to SQLite. Import uses event times and reports unique, repeated, uncertain and unsupported records. A second import of unchanged files must add zero events.

Reports should include the reporting zone, interval, local or shared scope, units, missing coverage and last successful collection. A user should be able to drill down from a token discrepancy to a safe reason such as inherited history or an unknown pricing tier.

## Add live collection

```sh
ai-exporter configure claude --dry-run
ai-exporter configure codex --dry-run
ai-exporter doctor
ai-exporter serve
```

Preview the exact provider-specific changes with sensitive values omitted. Applying changes requires an explicit action and must preserve unrelated settings, managed policy and existing status lines. Provide rollback for changes owned by this application. Do not edit credentials. A failed collector must leave other healthy providers usable.

### Proposed TOML

For an offline installation, select the local store.

```toml
[storage]
mode = "sqlite"
```

For SQL-only operation use `mode = "postgres"` with the PostgreSQL section below and omit SQLite and sync. This example shows a machine with explicit hybrid storage and local metrics reception.

```toml
[storage]
mode = "hybrid"

[sqlite]
path = "state/usage.db"

[postgres]
url_env = "AI_EXPORTER_DATABASE_URL"

[sync]
interval = "30s"
batch_size = 500

[collectors.claude]
mode = "hybrid"

[collectors.codex]
mode = "hybrid"

[collectors.antigravity]
mode = "passive"

[receivers.otlp]
enabled = true
http_listen = "127.0.0.1:4318"
grpc_listen = "127.0.0.1:4317"

[exporters.prometheus]
enabled = true
listen = "127.0.0.1:9108"

[exporters.otlp]
enabled = false

[attribution]
project = false
git_repository = false
username = false

[projects]
"~/work/example" = "example"
```

Storage and collector modes are independent. For a collector, `passive` reads local records, `otel` accepts native telemetry, `hybrid` applies both with [source precedence](accounting.md), and `auto` discovers available inputs without modifying a provider. Project aliases only apply after opt-in. Validate unknown keys, unavailable backends, unsafe binds and missing secret references before listening.

## Operate and recover

The [terminal status command](terminal.md) reads the authenticated live dashboard and can render a prompt, JSON or Waybar output.

If a pipe closes or the output device fails, the CLI exits with status 1. A message beginning `Operation committed` means the data or configuration was saved before the confirmation failed. Inspect the result before retrying. For example, after `correct --apply`, use `explain` with the same history and scope to check the selected revision and `verify` to check the totals. A preview makes no change. Discard incomplete output and repeat a read-only report with a working destination.

`report` and `explain` identify invalid price tables, statement settings, assignments, output formats and time zones with fixed diagnostics. They omit private paths, aliases and file contents. Check the relevant [history options](history.md) before changing the store.

| Proposed command family | Expected behavior |
| --- | --- |
| `models`, `quota`, `doctor` | Show support by version, coverage, timestamps, destination health and safe remediation |
| `report --month --format csv`, `export` | Produce stable machine-readable summaries with units. Provide JSON and CSV. Protect spreadsheet consumers against formula interpretation |
| `replay`, `reconcile`, `verify` | Recompute selected sources, compare replicas and verify totals with explicit exclusions |
| `migrate --from sqlite --to postgres --dry-run` | Preview schema compatibility, pending deliveries and counts before any switch |
| `backup`, `restore --verify-only` | Produce or check a consistent snapshot without overwriting the live store |
| `retention status`, `maintenance compact` | Explain deletion boundaries and recover space safely |

## Live forecast access

The separate loopback scrape listener implements `GET /api/v1/forecast` when it has a private scrape credential and a forecast directory. The [OpenAPI contract](openapi.json) specifies local scope and the scrape bearer. See [recording and scenario assumptions](forecast.md) before enabling this route. This file-backed endpoint never queries the report ledger or fetches provider data.

## Read-only HTTP API

The [private daily report](history.md#private-report-endpoint) runs on the historical listener. On the separate live listener, `serve --dashboard` enables `GET /api/v1/usage/live` under the same bearer as `/metrics`. Existing clients can keep using `GET /api/v1/activity`, the live usage URL in v0.2 RC2. Both paths share the same handler. Missing or incorrect credentials return 401. Authenticated requests with query parameters return 400. Successful snapshots use `Cache-Control: no-store` and a 512 KiB response limit.

The live endpoint projects selected readings directly from that registry, preserving quota scope and last observation. A missing series returns null. Ambiguous balances are withheld. The response includes process scope, collection time and quality. A failed reader, parse error, accounting discrepancy or ambiguous meter yields `partial`. A failed configured quota reader counts even when its transcript remains readable. A valid reading that expires leaves reader health unchanged. A failed forecast recorder also marks quality partial. Only a standalone quota feed with token collection explicitly disabled can establish reader health from quota alone. With native OTLP enabled, `native_up` combines the token and native checks. A failure in either gives `partial`, even with healthy files or quota. Until both checks arrive the result is `unknown` unless a failure is known. A configured file reader needs its own first check, even when the same agent’s native writer is already healthy. Until then quality stays `unknown` unless a failure is known. Otherwise `readers_up` means checks passed for the selected readers. This cannot establish that every source was selected. The [OpenAPI contract](openapi.json) records limits and optional fields.

Starting with v0.2 RC2, the endpoint also returns `provider_tokens` with the same dimensions as [the scrape](metrics.md#token-consumption). This is a subset of classified tokens. Independent series may be sampled during an update, so avoid subtracting one series from another to infer missing attribution. Reader diagnostics include the latest quota check, cumulative parse errors and accounting discrepancies, session starts, turn completions and observed versions. Missing counts are null. No version seen yields an empty list. The optional `forecast_recorder_up` describes the whole profile.

The current source also exposes `tokens_up`, the latest token check alongside file access. A failure marks the snapshot partial. Each reader’s `exclusions` object breaks down existing discrepancies by [accounting reason](metrics.md#reader-health-and-accounting-quality). An empty object means no reasons observed. Never add these counts to discrepancies or use them to estimate missed tokens. Clients reading older snapshots should tolerate missing fields.

The following table describes target coverage including proposed routes. Keep query access private by default. Restrict remote clients to authorized accounts, enforce request limits, paginate long intervals and return structured errors without filesystem details. Never expose a SQL console, raw transcripts or configuration mutations.

| Route | Proposed answer |
| --- | --- |
| `GET /api/v1/usage`, `GET /api/v1/usage/daily` | Totals grouped by allowed dimensions for a bounded interval and time zone |
| `GET /api/v1/models`, `GET /api/v1/providers` | Catalog and capabilities by version |
| `GET /api/v1/quotas`, `GET /api/v1/costs` | Per-window observations and separately labeled estimates and charges |
| `GET /api/v1/health`, `GET /api/v1/collectors`, `GET /api/v1/sync` | Safe operational state and coverage |
| `GET /healthz`, `GET /readyz` | Liveness and readiness for the selected durability mode |
| `GET /metrics` | Prometheus exposition with bounded labels |

A hybrid installation can remain locally ready while reporting delayed fleet synchronization. A direct PostgreSQL writer without a durable destination must signal impaired readiness. All measurement responses distinguish unknown values from observed zero.
