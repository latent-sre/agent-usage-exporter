# Accounting and provider contracts

The first question a report must answer is “Where did this number come from?” A measurement can describe one request, an interval of activity, a snapshot of a shared limit, or a payment. Each requires a different calculation.

## One example to implement first

Use these synthetic inputs in all three storage modes.

| Input | Expected effect |
| --- | --- |
| Session A records request R with 1,000 total input tokens, 600 of them cached, and 80 output tokens | Count 1,080 tokens. Cache reads are a subset in this example |
| A fork copies R and another machine imports the original file | Still one request and 1,080 tokens |
| A live OTLP histogram covers those same tokens | Show live activity. Keep the historical total at 1,080 |
| A later authoritative revision of R finalizes output at 90 | Correct the original time bucket to 1,090. Keep the revision evidence |
| A delayed replica resends the old 80-token result | Preserve the newer revision. If ordering cannot be established, flag the conflict |
| Two machines report 65% used on the same account and window | Show 35% remaining once. Hide the numeric reading when stale |

This example specifies inclusive input. Other providers can report uncached input and cache reads as separate quantities. The adapter must establish which interpretation applies.

## Who owns each number?

| Measurement | Primary source | Fallback and limits |
| --- | --- | --- |
| Historical requests and tokens | Identifiable provider usage records | Aggregate-only OTel data lives in a separate series with its own coverage |
| Live activity and latency | Native metrics, then approved traces | An incremental file observation can supply activity if the native source is unavailable |
| Remaining capacity and resets | Provider quota readings | Display age and last success. Missing windows remain unknown |
| Estimated cost | Versioned pricing applied to reconciled quantities | Report unpriced usage separately |
| Actual expenditure | Recorded payments, credits, invoices and provider charges | Never infer a payment from a token count |

Assign one active source to each live measure per producer and interval. Record changes in coverage when switching. OTLP-only mode must remain useful without implying that aggregated intervals can prove request-level totals.

## Provider adapters

| Adapter | Planned inputs | Main parser hazards |
| --- | --- | --- |
| Claude Code | Recursive `~/.claude/projects/**/*.jsonl`, native OTel, optional [status line](https://code.claude.com/docs/en/statusline) integration | Nested subagents, repeated message fragments, missing identifiers and revised counts. Context occupancy is a snapshot |
| Codex | Both `~/.codex/sessions/` and `~/.codex/archived_sessions/`, native OTel and supported [app-server](https://developers.openai.com/codex/app-server/) quota readings | Running totals, restored history, forks, cache and reasoning subtotals, simultaneous sessions |
| Antigravity CLI | `~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript.jsonl`, optional read-only conversation databases, [quota command](https://antigravity.google/docs/cli/reference/) and [status line](https://antigravity.google/docs/cli/statusline/) | Step identity is local to a conversation. Validate cache semantics, model changes, child steps and quota bucket units |
| Generic OpenTelemetry | Explicit mappings of [GenAI semantic conventions](https://github.com/open-telemetry/semantic-conventions-genai) and versioned vendor metrics | Histogram counts, sums and units differ. Preserve unknown versions as unsupported diagnostics |

Treat paths and formats as detection hints. Respect explicit roots and supported provider overrides. Select one reader for each overlapping source, including headless results and transcripts. Detect capability per installed version. Do not decrypt credentials or automate sign-in.

## Identity and corrections

1. Partition data by a configured account namespace, provider and source kind. Keep CLI, model publisher, billing platform, model revision, subscription, workload, host and project separate. The same model can be billed by different services.
2. Prefer stable provider request identifiers. For Claude, test the request/message pair across the entire account. For Codex, separate inherited activity from new usage and derive increments only from compatible baselines. For agy, qualify step indices with conversation identity.
3. Use opaque, consistently scoped identifiers for correlation. Host, filename and byte offset describe where a record was found. A copied file must preserve event identity. Never deduplicate solely by timestamp or equal token counts.
4. Distinguish a repeat, a verified newer revision and an unresolved conflict. Persist revision provenance and parser version. Isolate uncertain matches from verified totals and expose their count. Late corrections update the original event time.
5. Count a child request once. A parent rollup may include the child for display. Never add the rollup back into the global total.

Represent usage as typed integer fields with units, inclusion rules and source time. Keep observation and ingestion times separate. Store UTC timestamps. Apply the selected reporting time zone and billing window at query time, including daylight-saving transitions. Treat intervals as half-open.

## Reporting confidence and cost

Report provenance (observed, calculated or estimated), reconciliation status and freshness (current, partial, stale or unknown) independently. A stale estimate and an unavailable value need different explanations. Include source coverage, excluded records, parser versions and pricing version in `explain`.

Store effective-dated, offline pricing by provider, model, tier, unit and currency. Use exact decimal or scaled integer amounts with explicit rounding. Preserve original currency and require an explicit exchange rate to combine currencies. Support operator overrides and separate subscription fees, additional charges, credits and API-equivalent value. An illustrative $3,000 estimate on a $200 subscription yields a 15× ratio. It cannot establish $2,800 in cash savings.

Quota identity includes account, provider bucket, window and reset boundary. Show remaining amounts in their native units when a denominator is unavailable. Reject older observations superseded by a reset. Track independent five-hour, weekly and model-specific limits only where reported. Never derive a missing quota from local tokens.

## Diagnostics

`verify` should independently compare source records, recorded totals, uncertain matches and delivery acknowledgments. Report differences between live and persisted data only on comparable windows. Explain discrepancies such as historical imports, missing archives, short-lived processes and partial native coverage. A parser update can recompute derived fields from retained facts. Reinterpreting a discarded field requires the original source to be available.
