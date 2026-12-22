# Copilot CLI and Cursor reader evaluation

**Try Copilot CLI request records first.** In a resumed local session we
could identify two separate requests, account for cached and reasoning
tokens, and compare them with two other sources. For Cursor, first obtain
a successful, approved print-mode sample with an independent usage record.
Neither provider is enabled in the exporter.

These Linux amd64 trials ran on 2026-12-21 with disposable homes and
external networking disabled. Commands used synthetic prompts only.
No provider credentials, account usage, real charges or quota observations
were involved. The trials concern **source selection**. Exporter, Grafana
and downstream OTLP checks for these providers remain open.

## Comparison

Use the same accounting question for both tools. A request consumes
1,000 input tokens including 600 cached, and 80 output tokens including
30 reasoning. A resumed session repeats the request. The expected total
is 2,160. Replaying a copy must leave that number unchanged.

| Question | Copilot CLI 1.0.129 | Cursor Agent 2026.12.15-99da7c2 |
| --- | --- | --- |
| Can the client use a synthetic model server? | Yes, using the OpenAI-compatible provider | The endpoint option targets Cursor's own service. No successful synthetic generation was established |
| Which evidence is available locally? | Two per-request records in the session, two SQLite usage rows and per-process OTLP counters | Print mode offers JSON and stream JSON. Neither failed-run case produced a usable token reading |
| How should missing data appear? | Preserve absent measurements separately from explicit zeros | Unavailable on failed, unauthenticated or unmetered turns |
| First implementation to investigate | One opt-in, incremental session reader | A scoped print-result reader once the success contract is verified |

## Copilot CLI

Run the [pinned CLI](https://github.com/github/copilot-cli/releases/tag/v1.0.129)
with a fresh home. Use `copilot help providers` and `copilot help monitoring`
from that version. Set `COPILOT_PROVIDER_TYPE=openai`,
`COPILOT_PROVIDER_WIRE_API=completions` and `COPILOT_PROVIDER_BASE_URL` to the
loopback server's `/v1`. Supply a dummy key only inside the isolated test.
Run `copilot -p 'Reply with OK only. Do not use tools.' --model demo --output-format json --no-auto-update --no-ask-user`
and repeat with `--resume=<session-id>`. The test server supplied one
completion per invocation. Each final usage object carried the following
invented OpenAI-compatible values.

```json
{
  "prompt_tokens": 1000,
  "completion_tokens": 80,
  "total_tokens": 1080,
  "prompt_tokens_details": {"cached_tokens": 600},
  "completion_tokens_details": {"reasoning_tokens": 30}
}
```

| Source | Observed result | Consequence |
| --- | --- | --- |
| `session.usage_record` in `session-state/<session-id>/events.jsonl` | Two distinct records with 1,000 input, 80 output, 600 cache read, 0 cache write and 30 reasoning each | Count both requests. Treat cache read and reasoning as included for this provider shape |
| `session.shutdown` | First summary 1,080, next summary 2,160 | Adding the snapshots gives 3,240, an overcount of 1,080 |
| `assistant_usage_events` in the CLI's SQLite store | Two rows matched all five quantities. Their event IDs did not match the JSONL usage record IDs | Use as a cross-check until a reliable join exists |
| Terminal JSON result | Usage listed premium requests, durations and code changes | It cannot establish the token total in the tested mode |
| OpenTelemetry | Cumulative token sums, operation histograms and multiple spans describe overlapping work | Select one representation and one writer per scope |

The JSONL event's `data.usage.accounting` included `sourceSessionId`,
`sequence` and `usageId`. Test those fields as private identity evidence
under copied logs, retries, forks, truncation and restarts. Keep prompt
content, paths, identifiers and tool definitions out of diagnostics and
labels. No cross-copy identity guarantee follows from two records.

The [monitoring feed](https://docs.github.com/en/copilot/reference/enterprise-administrators/opentelemetry-reference)
worked with HTTP/Protobuf and HTTP/JSON. The measured
`gen_ai.client.inference.usage.*` sums used `{token}`. Each short process
emitted one batch. Requesting delta temporality still yielded cumulative
sums in the JSON trial. The resource's `service.instance.id` changed
between launches. A first-point baseline can therefore hide the entire
request. A metrics-only option could share the exporter's
[GenAI mapping](../../src/mapping.rs) once writer identity, modality
and first-point handling are proved. Do not assign Copilot to another
agent's mapping to obtain a number.

[Tokscale's session reader](https://github.com/junhoyeo/tokscale/blob/fa4556ad/crates/tokscale-core/src/sessions/copilot_session_state.rs)
also considers usage records and shutdown evidence. Start with request
records alone. Before supporting older formats, prove a fallback cannot
overlap an already credited request. Repeat against the hosted Copilot
service before extending the local provider findings to GitHub billing.

## Cursor

The [official installer](https://cursor.com/install) selected the Linux
x64 package above. Its archive matched the published checksum. Run the
extracted `cursor-agent` by absolute path in a disposable directory.
The installer would also replace the generic `agent` command.

The test used `--mode ask --print` with `--output-format json` and
`--output-format stream-json`. For each format, try a signed-out invocation
and a synthetic key with an unreachable loopback endpoint. All four exited
with status 1 and provided no usage fields. This establishes failure behavior
only. A [community report](https://forum.cursor.com/t/cursor-agent-acp-never-reports-token-usage-over-acp-though-p-output-format-json-does/171923)
describes usage in successful print results and gaps in ACP. Verify each
entry point separately.

For a positive trial, compare two successful requests in one resumed chat
with an independently authorized usage export. Determine whether the
result is per turn or cumulative, whether cache is included, and which
identifier survives replay. Require a stable request key or a single
authoritative source. A conversation alone can contain many requests.

The [team Admin API](https://docs.grok.com/build/agents-window/account/teams/admin-api)
offers paginated usage events at hourly granularity. Its product field
does not isolate CLI traffic. Use it for reconciliation only with
authorized team access. [Tokscale's Cursor reader](https://github.com/junhoyeo/tokscale/blob/fa4556ad/crates/tokscale-core/src/sessions/cursor.rs)
uses cached dashboard exports. A user-supplied export could be useful for
history without collecting browser credentials. Neither route alone proves
a fresh CLI increment.
