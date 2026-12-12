# OpenTelemetry, Prometheus and Grafana

**v0.1 requires bidirectional OTLP metrics over HTTP/protobuf and gRPC.** Passive file readers need no inbound OTLP listener. A collector-only installation needs no transcript access. An existing observability stack can consume normalized metrics without adopting a particular database.

## First export walkthrough

**Planned acceptance test.** Run locally with isolated test destinations. The first implementation should emit one series, `ai_tokens_total{agent="claude",model="demo",type="output"}`, with a bounded agent and model value. Make it easy to distinguish no activity from a failed source. A successful scrape alone cannot establish that the CLI is being read.

1. **Baseline.** Begin with a synthetic file containing old usage. Start the exporter with that file as its only input. Confirm a successful collection and zero live credit for existing records. If the series appears only after its first event, append a separate warm-up event. Capture the baseline scrape before measuring the next change.
2. **Append.** Write half of a new record, then finish it with 80 output tokens. Expect no change until complete, then a delta of 80. Repeat the same identifiable request, rotate the file and restart the process. Expect no additional credit. A fresh request with the same token count must still add 80.
3. **Scrape and query.** Scrape `/metrics` with Alloy and forward to an isolated Prometheus instance. Compare two raw samples for the same series across a single controlled increment without a restart. The difference must be 80. Render the same query in Grafana. Check the live rate panel separately from this exact counter test.
4. **Check the second output.** Capture a separate collector baseline and repeat the controlled increment. Decode the normalized OTLP metrics. Inspect the instrument, unit, attributes, timestamps and temporality. Expect 80 for the new interval or an increase of 80 between cumulative samples. Keep this copy out of the scrape backend.
5. **Check the second input.** Repeat using native OTLP as the selected writer with a matching file observation. Verify a single live increment. Run the HTTP/protobuf and gRPC tests in both directions. With an aggregate-only sender, report interval coverage and omit request-level claims.
6. **Repeat with real clients.** After synthetic privacy checks, observe a new turn from each CLI on an authorized machine. Record the tested version, input path type, supported fields, measured delta and delivery delay at each hop. A turn may contain multiple requests. Compare against the sum of independently verified increments, never a fixed 80. Keep the original records local.

### Provider checks

| First supported path | What must be demonstrated |
| --- | --- |
| Claude Code — recursive local usage and native metrics | Repeated message fragments and a copied request in a second session produce a single live increment. A revision updates historical evidence separately |
| Codex — session records and native metrics | A running output total changing from 120 to 200 contributes 80. A fork with the same inherited total contributes zero. For an OTLP histogram, inspect token sums and units separately from observation counts |
| Antigravity CLI — interactive transcripts and headless results | Select one representation of a step, export it to both sinks and handle a missing model without guessing. Keep cache figures separate until their inclusion rules are established |

### Failure checks before the preview

- Pause an output, exhaust its bounded queue and recover it. The other output continues. Report retries, dropped points, backlog and last successful delivery per configured destination. Distinguish sending a batch from proving downstream storage.
- Lose an acknowledgment and resend the interval. [OTLP permits duplicate delivery](https://opentelemetry.io/docs/specs/otlp/). Suppress known repeats, flag unresolved overlap and avoid claiming end-to-end exactly-once delivery.
- Stop a writer, fall back to files and resume native output. Establish a new baseline at each switch. Mark gaps and suppress overlap where the boundaries are uncertain. A stale quota becomes unknown, never an apparent reset.
- Feed an unsupported CLI record and a synthetic secret marker. Continue collecting from healthy sources and verify that the marker is absent from exposition, decoded exports, logs, queues and diagnostics.

## Signal and transport contract

| Surface | v0.1 behavior |
| --- | --- |
| HTTP input | Opt-in loopback receiver on port 4318, binary Protobuf at `/v1/metrics` |
| gRPC input | Opt-in loopback receiver on port 4317 using the OTLP metrics service |
| OTLP output | Independently configured HTTP/protobuf or gRPC destinations, bounded queues, timeouts and per-destination health |
| Prometheus | Local `/metrics` endpoint on port 9108 with cumulative counters, gauges and histograms |
| Logs and traces | Define sanitizer and routing interfaces in v0.1. Keep signals disabled unless safe handling and explicit opt-in are tested |

Follow the [OTLP specification](https://opentelemetry.io/docs/specs/otlp/) for payloads, partial success and retryable errors. Reject unsupported signals explicitly. Limit decoded size, concurrency, attribute counts, series cardinality and request time. Reject loops back into the same receiver. Keep credentials separate for each destination and require authenticated, encrypted access for remote connections.

## Sources and meaning

- [Claude Code](https://code.claude.com/docs/en/monitoring-usage) can supply native counters such as `claude_code.token.usage`. Keep token classes distinct. Reject identifying resource attributes even on metrics-only input.
- [Codex](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/otel/README.md) exposes a metrics exporter independent of logs and traces. Check the sum, count, units and token type of a turn histogram against the installed version. A histogram count measures observations.
- [Antigravity CLI](https://antigravity.google/docs/cli/headless/) supplies structured usage on headless runs. Start with passive records for interactive history and emit normalized metrics over OTLP. Native OTLP support remains [unconfirmed](https://github.com/google-antigravity/antigravity-cli/issues/366).
- Generic producers use explicit, versioned GenAI mappings. Preserve units and distinguish requested and served models. Reject unsafe attributes and expose counts of unsupported instruments.

## Prevent overlap

[OpenTelemetry's metrics model](https://opentelemetry.io/docs/specs/otel/metrics/data-model/) requires distinct writers to remain distinguishable. Preserve a private, short-lived stream identity through conversion, then aggregate to bounded labels. Never put a raw account, request or session ID in a metric label.

Both Claude Code and Codex document delta defaults for their OTLP metrics. Support delta and cumulative inputs. Track start/end time, producer, unit, instrument, attributes, temporality and histogram boundaries. Separate restarted processes and detect repeated or overlapping intervals. If two streams cannot be disambiguated, expose degraded coverage. Never silently add overlapping totals. Settle a policy for ambiguous or reordered intervals with real client fixtures.

The live pipeline has one selected writer per measure and producer. The historical ledger follows [separate authority rules](accounting.md). Replaying a month of files must leave today's live consumption unchanged. Do not send two copies of a series into the same backend through a scrape and OTLP forwarding. On multiple hosts expose local activity per host and deduplicate shared quotas in the reporting layer.

## Proposed instruments

| Instrument | Type and meaning |
| --- | --- |
| `ai_tokens_total{agent,model,type}` | Counter of live activity by disjoint token category where known |
| `ai_sessions_active{agent}`, `ai_turns_total{agent}` | Current sessions and completed turns with reliable lifecycle data |
| `ai_request_duration_seconds{agent,model}` | Histogram only where an actual duration is available |
| `ai_estimated_cost_usd_total{agent,model}` | Live estimated USD value for priced observations only |
| `ai_quota_remaining_ratio{agent,window}` | Fresh fraction in the range 0–1 for the selected scope |
| `ai_quota_reset_timestamp_seconds{agent,window}` | Provider reset time in Unix seconds |
| `ai_collector_up{agent}`, `ai_collector_last_success_timestamp_seconds{agent}` | Health and age by adapter |
| `ai_collector_parse_errors_total{agent,reason}` | Counter with a fixed set of error classes |
| `ai_sync_pending_events`, `ai_sync_oldest_pending_timestamp_seconds` | Local outbox size and age input |
| `ai_sync_last_success_timestamp_seconds`, `ai_sync_reconciliation_discrepancies` | Last delivery and unresolved differences |

For multiple accounts require an explicitly configured bounded scope alias or omit account-specific series. Limit models to a managed catalog with an unknown bucket. Add exporter self-observation for scan duration, ingest volume, rejected data, destination failures and queue pressure. Exclude self-instrumentation from agent totals.

## Grafana experience

Ship a starter dashboard and advisory rules for Prometheus with optional shared SQL views. Keep datasource identifiers configurable. A local Alloy scrape can use the existing remote-write path without opening any central listener. A separate example should route OTLP through an OpenTelemetry Collector.

| Panel | Source and interpretation |
| --- | --- |
| Capacity and reset | Fresh provider observations. Distinguish unknown, unsupported, stale and exhausted |
| Activity | Live tokens per minute, sessions, tool calls, error rates, retries and latency when available |
| Consumption and efficiency | Usage, cache ratios with verified denominators, reasoning and agent comparisons |
| Historical reports | Event-time accounting views for month totals, prices, subscription charges and corrections |
| Reliability | Collector age, parser errors, uncertain matches, failed exports and queue backlog |

Use [restricted SQL readers](https://grafana.com/docs/grafana/latest/datasources/postgres/configure/) for PostgreSQL. SQLite users can access the same historical reports through CLI and API. Prometheus [range increases](https://prometheus.io/docs/prometheus/latest/querying/functions/) can be extrapolated, so label them as operational estimates.

Proposed PromQL for live output tokens per minute, averaged over five minutes

```promql
sum by (agent) (rate(ai_tokens_total{type="output"}[5m])) * 60
```

Test advisory thresholds at 20% and 5% remaining with a fresh quota observation. Suppress capacity alarms on stale data and show a collection warning. Forecasting, automatic provider switching and paging policies remain outside the initial defaults.
