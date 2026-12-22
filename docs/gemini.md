# Gemini CLI native usage

The source build supports the [Gemini CLI metrics feed](https://geminicli.com/docs/cli/telemetry/). It requires an explicit native mapping. It never opens a Gemini account, chat history or cache. This is separate from Antigravity even when the model names match.

## Set up a private local feed

Use an isolated single-user machine for the example. Create the [receiver token](preview.md#native-claude-opt-in) in a private file called `receiver.token`. Start one receiver in a new profile.

```sh
agent-usage-exporter serve --port 9108 --state-dir gemini-state \
  --native-mapping gemini --receive-http 24318 --receiver-token-file receiver.token
```

In a separate terminal, run an OpenTelemetry Collector with the [metrics-only relay](../examples/gemini-collector.yml). Its input accepts unauthenticated loopback requests. Keep it off shared hosts. The relay drops other metrics and all resource and scope attributes, retains just four point attributes and authenticates to the exporter. No logs or traces pipeline is configured. Keep request logging disabled. Use a separate collector or distinct listener for **outbound** metrics.

```sh
AUE_RECEIVER_TOKEN="$(cat receiver.token)" otelcol --config=examples/gemini-collector.yml
```

For an approved Gemini CLI run, set these values only for that invocation. Check local settings for conflicting output files or header overrides first. The source may include private attributes before filtering.

```sh
GEMINI_TELEMETRY_ENABLED=true GEMINI_TELEMETRY_TARGET=local \
GEMINI_TELEMETRY_OTLP_PROTOCOL=http GEMINI_TELEMETRY_OTLP_ENDPOINT=http://127.0.0.1:14318 \
GEMINI_TELEMETRY_LOG_PROMPTS=false GEMINI_TELEMETRY_TRACES_ENABLED=false gemini
```

Watch incoming point and rejection counts. To stop, exit the private relay and remove the per-invocation settings. This source provides live usage only. Historical import, account attribution, quotas and Gemini CLI sign-in have not been qualified.

**Keep the relay between the CLI and exporter.** In the [CLI trial](#gemini-cli-0741-trial),
the client sent HTTP/JSON. The exporter's HTTP receiver expects Protobuf.
The client also attempted to send logs and traces with the flags above.
Use a dedicated listener with only a metrics pipeline. Keep access logs,
debug exporters and payload capture off. Do not send the unfiltered feed to
a shared telemetry endpoint.

To check a new session, wait for the first nonempty token export before
starting the next turn in the same process, session and model. The first
reading sets the baseline. A pair of one-shot commands can produce two
baselines and zero live usage. A newly observed token class has its own
baseline. Compare only classes present in both readings.

## Counting and coverage

The [instrument](https://github.com/google-gemini/gemini-cli/blob/84cf74b1/packages/core/src/telemetry/metrics.ts#L134-L143) is a monotonic Sum called `gemini_cli.token.usage` with an empty unit. The mapping requires string `session.id`, `model` and `type`. Installation ID, when present, also participates in the private stream identity. Raw identifiers, prompts, arbitrary model names and email addresses never become output attributes. Unknown models use `unknown`. The simultaneously emitted generic GenAI histogram earns no second credit.

The [Gemini fields](https://github.com/google-gemini/gemini-cli/blob/84cf74b1/packages/core/src/telemetry/types.ts#L688-L694) follow [Google's usage metadata](https://ai.google.dev/api/generate-content#UsageMetadata). Each output is in tokens, tagged by agent `gemini`, bounded model and type. Missing classes stay absent. Independent counters cannot establish complete per-request breakdowns.

| Native type | Example increment | Prometheus / OTLP |
| --- | ---: | --- |
| input | 1,000 | `ai_tokens_total` / `ai_tokens`, input_inclusive |
| cache | 600 | `ai_included_tokens_total` / `ai_included_tokens`, cache_read, already included in input |
| output | 50 | `ai_tokens_total` / `ai_tokens`, output |
| thought | 30 | `ai_tokens_total` / `ai_tokens`, reasoning |
| tool | 7 | `ai_tokens_total` / `ai_tokens`, tool_input |

First cumulative points and resets establish a baseline, so a short session with one export may show no increase. Keep the same installation and session attributes across retries and transports. The shared receiver rejects overlaps and ignores exact replay. Rewrites or changes in stream identity can limit coverage. Check `ai_exporter_metrics_rejected_total` for unexpected names or invalid points.

## Reproduce without an account

Run `cargo test --locked --test live gemini_cli_counts` and the [stack exercise](../examples/README.md) with `--native gemini --alloy`. On Linux amd64, a synthetic fixture matching upstream revision `84cf74b1` (package version `0.76.0-nightly.20261215.ga637190d5`) sent the same cumulative streams over HTTP and gRPC. The raw scrape, Prometheus via Alloy, Grafana and both decoded OTLP outputs recorded zero on baseline then **1,087 tokens** once. Grafana's native subtotal panel showed 600 included cache tokens. A separate Collector 0.167.0 trial with the sample relay dropped an unrelated counter and forwarded only the two synthetic observations, giving a 1,000-token increase. These are wire tests, without a real CLI session.

## Gemini CLI 0.74.1 trial

On 2026-12-21, the actual Linux amd64 CLI ran against a loopback model
server in a network namespace with no external connection. The server
returned invented usage metadata. No Google account or provider traffic
was involved. The exporter was the amd64 archive from
[RC3 source build `e52dd6c`](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50589565510).

The one-shot JSON command emitted one cumulative batch. For the two-turn
test, one Agent Client Protocol (ACP) session used `gemini-2.5-pro`. The
client sent the second prompt only after observing the first metrics
batch. Each response included the same quantities.

| Native type | First reading | Second reading | Live increase |
| --- | ---: | ---: | ---: |
| input | 1,000 | 2,000 | 1,000 |
| cache | 600 | 1,200 | 600 included in input |
| output | 50 | 100 | 50 |
| thought | 30 | 60 | 30 |
| tool | 7 | 14 | 7 |

The ACP response reported `totalTokens` of 1,050 for each turn, equal to
prompt plus candidate tokens. The model fixture and the one-shot JSON
report both gave 1,087. The 37-token difference is reasoning plus tool
input. Counting cache again would overstate the second turn by 600.

A local test receiver discarded non-metric requests and repeated each
metrics batch through the [relay filters](../examples/gemini-collector.yml).
Collector 0.167.0 forwarded the filtered points to Alloy 1.23.0, which
sent identical observations into both exporter transports. Three exports
including shutdown, five classes, two copies and two transports gave 60
received points with zero rejected. The raw scrape, Prometheus 3.17.0,
Grafana 13.4.0 panel queries and independently decoded OTLP HTTP and gRPC
outputs all showed zero on baseline, then **1,087 once**. The shutdown
export left the totals unchanged. This covers the CLI wire format and
replay behavior. A signed-in run still needs a separate comparison.
