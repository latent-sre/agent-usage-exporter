# Accounting and provider contracts

The first question a report must answer is “Where did this number come from?” A measurement can describe one request, an interval of activity, a snapshot of a shared limit, or a payment. Each requires a different calculation.

## Historical replay example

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
| [OpenCode](preview.md#opencode-live-input) ([history](history.md#opencode-snapshots) and live preview) | Explicitly selected read-only SQLite database | A fork can copy messages under new IDs. One model can be served through different providers. Keep incomplete usage, missing cost and unknown payer distinct |
| Generic OpenTelemetry | Explicit mappings of [GenAI semantic conventions](https://github.com/open-telemetry/semantic-conventions-genai) and versioned vendor metrics | Histogram counts, sums and units differ. Preserve unknown versions as unsupported diagnostics |

Treat paths and formats as detection hints. Respect explicit roots and supported provider overrides. Select one reader for each overlapping source, including headless results and transcripts. Detect capability per installed version. Do not decrypt credentials or automate sign-in.

## Usage attribution

**v0.2 decision.** Describe each accepted usage event along five independent dimensions. Adapters supply evidence to the shared accounting path. Each view groups the same reconciled events. Of these five, only agent and model appear on the existing [token series](metrics.md#token-consumption).

| Dimension | Source and boundary |
| --- | --- |
| Agent | The originating client selected by the adapter, such as `opencode` or `codex`. OpenCode's internal `agent` field can describe a role such as `build` |
| Provider | The service or route the client reports for this request. Normalize recognized IDs. Keep unknown custom endpoints private. The route may differ from the model publisher or the ultimate inference host |
| Model | The observed model ID mapped through the bounded model catalog. A model name alone cannot establish the provider or price |
| Billing method | Subscription, API billing, credits, local or unknown. Require event-specific evidence or a configured association valid at the event time. Missing or zero cost cannot distinguish these cases |
| Account | Optional operator-defined alias for an opaque account reference. Apply the [evidence rules](#account-attribution) and keep it in authorized reports only |

Keep an unresolved dimension separate and report the gap. Use the [service evidence rules](metrics.md#token-consumption) to distinguish absence from contradiction. Keep otherwise valid local usage. A later association can change a grouping without creating another request, changing the token total or replaying live counters. Keep provider-specific prices and shared quota out of the result until the required associations are established.

**Acceptance example.** The [synthetic OpenCode trial](../trials/parser-comparison/README.md#opencode-fork-and-provider-trial) has two eligible 1,080-token requests for the same model, one through OpenAI and one through OpenRouter. Add a distinct 80-token Codex request for the same model with explicit OpenAI evidence. By agent, expect 2,160 for OpenCode and 80 for Codex. By provider, expect 1,160 for OpenAI and 1,080 for OpenRouter. The model total stays 2,240. Reassigning an account alias must preserve these totals across the same set of events. The [mixed test](../examples/README.md#opencode-and-codex) verifies both routes in the historical report and at five live destinations. The [account test](../tests/history/opencode.rs) reassigns the 80-token event twice without changing the ledger digest. Contradictory provider evidence on an otherwise identical historical event moves its tokens to unknown. A live counter retains the original route. See [private assignments](history.md#report-time-assignments).

## Account attribution

Keep source discovery separate from billing identity. Record the evidence used for each association and its effective interval. A login change today cannot establish who paid for a session last month.

| Evidence | Permitted interpretation |
| --- | --- |
| Verified | A provider identifier with a documented meaning identifies the account for this event |
| Configured | An operator assigned an isolated profile or input root to an account |
| Observed | The account was observed during this session. Record the applicable time range |
| Inferred | A historical interval suggests an association. Require review before combining accounts |
| Unknown | Keep usage in its local source scope. Exclude it from account-specific quotas and shared totals until resolved |

Use opaque references. Keep unknown sources distinct across profiles. Treat conflicts as unresolved and support reassignment with a preview of the affected totals. Never drop anonymous activity from the local live view solely because the payer is unknown.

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

Use the reported duration and reset time to label a window. A field called `primary` can describe seven days. Preserve same-window decreases and conflicting readings as observations. Test a short dip followed by recovery, a real correction and a reset independently. A dip alone cannot prove replenishment.

## Audit and reconciliation

Reserve an optional opaque task association in v0.1. A task can span machines, agents, sessions and days. Association changes grouping only. Keep task keys and project names out of metric labels by default.

For a parser, identity or pricing correction, preview the period, affected event count and before/after quantities and amounts. Save the import manifest, versions, reason and correction revision using only retained safe evidence. Reproduce a prior report or state which missing evidence prevents that. A historical revision must not become new live consumption.

For later provider reconciliation, compare only compatible accounts, products, units and intervals. Preserve provider totals, local records and unexplained differences separately. A cloud session missing from local history could explain a difference. Leave its machine attribution unknown.

## Diagnostics

`verify` should independently compare source records, recorded totals, uncertain matches and delivery acknowledgments. Report differences between live and persisted data only on comparable windows. Explain discrepancies such as historical imports, missing archives, short-lived processes and partial native coverage. A parser update can recompute derived fields from retained facts. Reinterpreting a discarded field requires the original source to be available.
