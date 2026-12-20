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
