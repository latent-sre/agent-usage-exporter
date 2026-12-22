# Metrics catalog

**Preview contract.** See [implemented coverage](preview.md) before using these examples. Start with one output-token counter and the [first export walkthrough](telemetry.md). The first preview covers reliable usage, quota, capability and delivery measurements. Additional families below are conditional or later work. A provider can pass the token test even if it exposes no quota or latency data.

## How to read the tables

Each sample is synthetic. Its label keys are the complete application label set for that instrument. Scrape infrastructure may add target labels. The kind defines the [Prometheus representation](https://prometheus.io/docs/practices/naming/), [OTLP mapping](https://opentelemetry.io/docs/specs/otel/metrics/data-model/) and lifetime.

| Kind | Prometheus | OTLP output | Reset and missing data |
| --- | --- | --- | --- |
| C | Counter ending in `_total` | Cumulative monotonic Sum | Start a new sequence on exporter restart. Restore source checkpoints to avoid recounting. Never decrement a live counter for a correction |
| G | Gauge | Gauge | Replace on observation. Omit unavailable values. Expire stale current readings |
| H | Classic histogram | Cumulative explicit-bucket Histogram | Reset with the process. Observe only measured operations. Samples below show a single observation before bucketing |

For this project use the Prometheus base name as the OTLP instrument name, dropping the final `_total` for counters. Map labels to attributes. Units are seconds (`s`), Unix seconds for timestamps, tokens (`{token}`), USD (`USD`), dimensionless (`1`) for ratios and flags, and counts of the named objects otherwise. Native vendor and GenAI names are mapped **on input**. Test round trips for duplicated unit suffixes, counter suffixes and changes to histogram boundaries. For example, `ai_tokens_total` maps to `ai_tokens`, a monotonic Sum in `{token}`.

Only emit zero for a known zero. Once enabled, initialize bounded operational counters before the first event. Keep last-observation timestamps available after data expires. Omit a timestamp until the first observation. Missing data, disabled capabilities and exhausted quotas must remain distinguishable.

## Input coverage

Use this matrix to choose a reader. Each row covers the named entry point on Linux amd64. A CLI version identifies a tested sample. It does not guarantee support for other versions, plans or interfaces. The [installed checks](qualification.md#installed-cli-checks) distinguish original runs from replay. All repository fixtures are synthetic.

| CLI and entry point | Verified token and route evidence | Independent quota evidence and limits |
| --- | --- | --- |
| [Claude Code 2.1.346](https://code.claude.com/docs/en/monitoring-usage), print mode | Watched assistant JSONL and final JSON agreed across input, cache writes, cache reads and output. Native OTLP/HTTP token sums checked separately | [Status line](preview.md#claude-code-quota) weekly value and expiry observed separately. The published check gives no CLI version for that reading. Both windows together tested synthetically |
| [Codex 0.177.4](qualification.md#installed-cli-checks), `exec` | Fresh root session and completed turn. File deltas and independent OTLP/HTTP histograms agreed on 15,611 tokens after the first-response fix | [Quota snapshots](#quotas) require separate evidence. Native token totals supply no plan balance |
| Codex 0.177.3 [synthetic rollout](https://github.com/openai/codex/blob/640a5d9e2442628656617620ff45059c2c2aacc2/codex-rs/rollout/src/recorder_tests.rs#L806-L876) | Active and archived totals, session identity, bounded provider labels and [fork boundaries](#first-codex-response) | Synthetic concurrent sessions, expiry and reset ordering. Unresolved inheritance blocks quota updates |
| Codex 0.179.0 [materialized thread spawn](https://github.com/openai/codex/blob/rust-v0.179.0/codex-rs/core/src/agent/control_tests.rs#L2765-L2802), synthetic rollout | Verified copied parent header, inclusive child boundary, provider accounting, restart and history replay in the source build after RC2 | Copied quota ignored. Child quota tested separately. Nested and contradictory forks remain unqualified |
| [Antigravity CLI 1.6.1](qualification.md#antigravity-cli-161), print and interactive | Signed-in planner steps matched input, zero cache reads and inclusive output. The separate final JSON check split thinking from output and suppressed replay | Four status-line fractions, two reset times, missing resets and expiry checked across all five destinations |
| [Antigravity CLI 1.5.29](qualification.md#antigravity-cli-provider-check), print mode | Planner step and final result agreed on inclusive output. Replayed headless JSON counted once. Use only one representation per turn | No quota evidence from the [headless result](https://antigravity.google/docs/cli/headless/) |
| [Antigravity CLI 1.5.30](qualification.md#installed-cli-checks), interactive | Completed planner output observed. Input breakdown checked by [replay and synthetic fixtures](#implemented-coverage-with-synthetic-fixtures) | [Passive status line](qualification.md#passive-quota-checks) observed four fractions and three resets. Absolute amounts, disabled pools and reset transitions tested synthetically |
| [Gemini CLI 0.74.1](gemini.md#gemini-cli-0741-trial), headless and ACP | CLI-generated cumulative counters from synthetic model responses, filtered and replayed through HTTP and gRPC | Live metrics only. No signed-in account, history or quota evidence |
| [OpenCode 2.5.1 and 2.6.3](../trials/parser-comparison/README.md#opencode-settlement-and-price-coverage), `stats --standalone` and local SQLite | CLI-created databases with synthetic WAL commits, five token classes, pre-fork copies, provider grouping, in-place completion and history replay. See [live operating limits](preview.md#opencode-live-input) | No account, quota or payer proof from SQLite. [Go capture](#opencode-go) tested synthetically across three windows, expiry and renewal. [Signed-in checks](preview.md#qualifying-opencode-account-evidence) remain open |
| Generic GenAI revision 203e363, synthetic OTLP | Explicit inference counters with inclusive parents | No quota mapping or automatic fallback to legacy histograms |

The following sources are candidates for further qualification. A signal listed here can still be unavailable for the tested entry point.

| Agent | Token and session evidence | Capacity and context evidence | Additional signals to qualify |
| --- | --- | --- | --- |
| `claude` | Recursive usage records and native OTLP | Optional status line snapshots | Native active time, code changes, commits, pull requests and permission decisions |
| `codex` | Current and archived sessions, turn deltas and native OTLP | Rate-limit snapshots and supported app-server interfaces | Request and turn durations, retries, errors and model changes |
| `agy` | Interactive step records or headless usage for the same run | Quota command and optional status line snapshots | Agent state and subagent observations |
| `gemini` | [Native token sums](gemini.md) | None | No history or quota source |
| `opencode` | Completed assistant messages from one SQLite file | [Go usage response](#opencode-go) | Other plans and context remain unverified |
| `generic` | Versioned OTel mappings with declared units | Only explicit mapped readings | Approved structured instruments |

Select one live writer per measure as described in [telemetry](telemetry.md). All agent families below apply only to verified inputs in this matrix. The exporter supplies its own health, delivery and storage measurements. Keep a specific capability disabled when the source lacks the needed evidence.

Use bounded agent, model, tool, reason, state and destination values. The [exact model allowlist](../src/provider.rs) includes selected [Claude](https://platform.claude.com/docs/en/models/overview) and [Codex](https://developers.openai.com/codex/models/) IDs. Unrecognized models map to `unknown`. Reserve explicit aliases for destinations and quota scopes. Never label by request, session, task, account ID, email, filesystem path, URL, raw tool name or error text. Keep execution mode and reasoning effort subject to separate cardinality review.

**v0.2 compatibility.** Use [usage attribution](accounting.md#usage-attribution) for scoped reports. Preserve the names, units, label sets and OTLP attribute sets of existing instruments. Qualifying OpenCode adds one bounded `agent` value. Keep account aliases and raw provider IDs out of labels and resource attributes. Introduce a provider or billing breakdown in telemetry only through a separately reviewed, bounded instrument. Check that existing Grafana totals remain unchanged when a breakdown is enabled. Never sum multiple views of the same requests.

## First preview

### Restart recovery

| Example | Kind | Source and meaning |
| --- | --- | --- |
| `ai_recovered_tokens_total{agent="codex"} 37` | C | Tokens recovered since this launch. Sum the available disjoint quantities and any unclassified residual once |
| `ai_collector_recovery_records_total{agent="claude",result="recovered"} 1` | C | Unique usage records on a resumed file. Results are `recovered`, `undated` or `outside_window` |

File writers expose these separately from live usage. Read the absolute value after readiness. Do not use recovery counters to estimate live rates or add them to overlapping history reports. Recovery does not increase live tokens, prices, turns, sessions or last-event time. An undated or out-of-window observation contributes no recovered tokens. Zero means nothing was recovered. It does not establish a gap-free observation window.

The [restart procedure](preview.md#restart-recovery) covers the eligibility rules. The [stack test](../examples/README.md#restart-recovery) compares both instruments at the scrape, backend, dashboard and OTLP receivers.

### Token consumption

| Example | Kind | Source and meaning |
| --- | --- | --- |
| `ai_tokens_total{agent="claude",model="demo",type="output"} 80` | C | Verified disjoint token contributions. Start with output, then add the categories below |
| `ai_provider_tokens_total{agent="opencode",model="gpt-5",provider="openai",type="output"} 50` | C | OpenCode and explicitly attributed Codex subset of classified tokens grouped by recorded service. Already included in `ai_tokens_total` |
| `ai_input_breakdown_complete{agent="claude"} 1` | G | File input starts at 1. A live credited request missing uncached input, cache reads or cache writes sets it to 0 until the process counters reset. Explicit zeroes are complete. Native Claude streams report 0 because their per-request alignment is unknown. Require 1 and a positive input total before displaying cache share |
| `ai_included_tokens_total{agent="codex",model="demo",type="cache_read"} 600` | C | Native cache read, cache write or reasoning subtotal. Never add to classified usage |
| `ai_reported_tokens_total{agent="codex",model="demo"} 1080` | C | Total explicitly supplied by the source, converted from running totals where necessary. Independent cross-check |
| `ai_unclassified_tokens_total{agent="codex",model="demo"} 37` | C | Known tokens with no safe allocation. Includes total-only events and verified residuals |

**Choose one counting basis per chart.** For the classified series use `input` for uncached input, `cache_read` and `cache_write` for separable input portions, `output` for non-reasoning output and `reasoning` for separable reasoning. When a source supplies only inclusive counts use `input_inclusive` or `output_inclusive` for that side and omit its components for that observation. Allow separate categories only when the inclusion rules are verified. Preserve [provider evidence and discrepancies](accounting.md) when unsure.

For example, 1,000 input including 600 cache reads and 80 output including 30 reasoning yields 400 input, 600 cache reads, 50 output and 30 reasoning. Classified usage is 1,080. If the provider also reported 1,080, adding the reported counter would double it. A separate total-only event of 37 adds 37 to reported and 37 to unclassified, with no classified increment. The two valid totals for that fixture are 1,117 reported or 1,080 classified plus 37 unclassified. Check reported coverage before comparing. Reject negative residuals and count a discrepancy.

For the additional provider breakdown, OTLP exports `ai_provider_tokens` as a cumulative monotonic Sum in `{token}` with the same four attributes and value 50 in the example. Map `model.providerID` to `openai`, `openrouter`, `anthropic`, `google`, `opencode` or `unknown`. Codex file collection uses [session metadata](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/protocol/src/protocol.rs#L3407) `payload.model_provider` with the same bounded IDs. For both agents absent or null routes omit the provider instrument and fall under `missing` in history. A copy or compatible header can supply missing metadata. Unrecognized or contradictory evidence stays `unknown` through quantity corrections. Never add these points to the main total. A route cannot establish a payer or the host that actually served a request. Other agents and native mappings omit this instrument.

OpenCode uses separate [Console](https://opencode.ai/docs/console/models/) and [Go](https://opencode.ai/docs/console/go/) model prefixes. The literal route `opencode` can match an offline rate. The distinct `opencode-go` route falls under `unknown` in v0.2, retaining the classified tokens and leaving them unpriced. Custom routes share this group, so it cannot measure Go alone. See the [paired trial](../trials/parser-comparison/README.md#opencode-settlement-and-price-coverage).

#### Implemented coverage with synthetic fixtures

| Source | Counting rule |
| --- | --- |
| OpenCode SQLite | Require a positive completion time at or after creation and nonnegative integer input, output, reasoning, cache read and cache write counts. All five are disjoint. Skip messages created before their forked session. A keyed message ID reserves one observation across scans and restarts. A message over 1 MiB or an invalid breakdown earns no partial credit |
| Claude assistant usage | The [uncached input and cache fields](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) are disjoint. Use `input_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens` and `output_tokens`. Never add nested cache lifetime subtotals again. Output and both request identifiers are required |
| Claude native | Map [token counter](https://code.claude.com/docs/en/monitoring-usage) types `input`, `cacheRead`, `cacheCreation` and `output` to `input`, `cache_read`, `cache_write` and `output`. Each stream has its own baseline |
| Codex session | Subtract adjacent compatible [running totals](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/protocol.rs) before splitting cached input and reasoning from their parents. When a subtotal is missing, emit the corresponding inclusive side. Use inclusive input for ambiguous cache writes. Use the [root rule](#first-codex-response) before ordinary deltas. Never add `last_token_usage` separately |
| Codex native | [Per-model turn histograms](https://github.com/openai/codex/blob/640a5d9e2442628656617620ff45059c2c2aacc2/codex-rs/core/src/state/turn_token_usage.rs) use `codex.turn.token_usage`, [empty unit](https://github.com/openai/codex/blob/640a5d9e2442628656617620ff45059c2c2aacc2/codex-rs/otel/src/metrics/client.rs) and `token_type`. Sum input and output separately as inclusive quantities. Report total independently. Track cached input, cache writes and reasoning as subtotals. Histogram count cannot establish a turn count. Independent intervals cannot prove a residual |
| Generic OTLP | [GenAI conventions at 203e363](https://github.com/open-telemetry/semantic-conventions-genai/blob/203e363943bd35b0f1d32cc9ba8bc17bb64b181d/docs/gen-ai/gen-ai-token-metrics.md) define monotonic `gen_ai.client.inference.usage.*` counters in `{token}`. Accept inclusive input and output and the three separate subtotals. Reject per-operation histograms and legacy names to prevent overlap |
| agy headless | Count one successful final result per fresh conversation. Require input plus output to equal total. Count cache reads separately, outside both input and reported total. Subtract explicit thinking from output and classify it as reasoning. Reject thinking above output. Without thinking use `output_inclusive`. No inferred timestamp |
| agy transcript | Count completed MODEL planner steps once per conversation and step index. Use `output_inclusive`, optional `input` and optional `cache_read`. Missing fields stay absent |

The [headless examples](https://antigravity.google/docs/cli/headless/) show input plus output matching total even with nonzero thinking and cache reads larger than input. The [interactive observations](https://github.com/rimio-ai/rimz/blob/main/docs/externals/agent-adapter/antigravity-reference.md) support the same input convention. This is a format assumption for transcript steps, without a per-step total to cross-check. Do not combine these representations. For example, 100 input, 400 cache reads and 80 output including 30 thinking give 580 classified, but the headless result reports 180. Neither number measures billed units.

The model allowlist recognizes exact `gemini-4-` suffixes `hydrogen-high`, `neon-high`, `neon-medium`, `neon-xhigh` and `carbon-medium`. No prefix matching or inferred prices. Missing or unrecognized models remain `unknown`.

A Codex `total_tokens` delta independently increments `ai_reported_tokens_total`. Any positive remainder after subtracting the disjoint classified deltas increments `ai_unclassified_tokens_total` and counts one live unclassified record. A total-only interval contributes entirely to that remainder. A field that reappears needs another reading before it can contribute a delta. This avoids reclassifying usage already counted during the gap. Missing reported totals can reduce coverage, so compare counters only for matching intervals. Known cache reads and reasoning set lower bounds for input and output when their parents are missing. For example, a ten-token increase cannot include 20 new cache reads. These lower bounds do not earn separate credit. Regressions, impossible splits and negative remainders count as discrepancies and leave the previous accepted baseline intact.

A missing counter interrupts classification but does not erase earlier evidence. For example, after 60 input and 40 output tokens, a total-only update of 110 provides ten unclassified tokens. A reading of 100 input and 120 total cannot leave room for the earlier 40 output. It increments `invalid_total` and leaves the accepted baseline at 110. The next valid reading of 140 adds 30 unclassified tokens. Subsequent comparable output can again earn output credit. An absent parent must also cover measured growth while it was missing. The [stack check](../examples/README.md#sparse-codex-counters) exercises this rule through both export paths.

A lower bound on a total can also constrain later readings. Suppose the total is 100 with 20 output. The next observation has 50 input and 20 output. At least 30 tokens were outside those two classes. Even if the next row shows only output, a later observation with 80 input and 40 output needs a total of at least 150. A total of 140 fails validation. A later valid observation still uses the last accepted baseline. These minimums never create token credit.

The same rule applies when input and output appear on separate rows. After a total of 100, an input reading of 50 and then an output reading of 20 establish that at least 30 tokens were outside those classes. A row with 60 input, 30 output and a total of 110 falls short by ten. The reader records one `invalid_total` exclusion and keeps the output baseline of 20. Cache reads and reasoning also have to fit together. A missing field can constrain subsequent readings without becoming a measurement.

#### First Codex response

Normally the first snapshot sets a baseline. A new paginated root or a verified thread spawn can instead establish zero at the session header. [Codex accumulates each response](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/protocol/src/protocol.rs#L2677-L2699) and records the same response in `last_token_usage`. The [reader](../src/provider.rs) uses that equality only as evidence of the first interval.

- For an ordinary root, require a dated ordinal-zero header with matching thread and session IDs and no parent, fork, attachment, history base or subagent boundary. An unexpected second header, an unreadable envelope or an unrecognized oversized row cancels the pending zero baseline. The [known oversized content prefixes](preview.md#recovery-boundaries) preserve it.
- For a direct thread spawn, require a dated paginated ordinal-zero header. The thread ID must differ from the session ID. The session ID, parent thread and parent in the thread-spawn source must agree. A fresh child has no fork marker or subagent boundary. A child with copied context must also name that parent as its fork source and declare a first child ordinal greater than one. At ordinal one, require the matching paginated root header. Reject attached threads, logical cutoffs or a referenced history base as evidence for this copied form.
- A fork marker, attachment, history base or logical cutoff requires a complete, consistent fork boundary. An invalid replacement header cannot authorize rows under the previous session. This includes a newline-terminated, truncated envelope whose type cannot be established. An unfinished line without a newline still waits for completion. Unresolved inheritance blocks token, model, turn and quota updates, including after a restart. Only a verified non-fork header can start a session.
- Reject a dated model context older than the pending root header. Without a valid context the model stays `unknown` and the interval stays unpriced.
- When [Codex supplies a subagent boundary](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/protocol/src/protocol.rs#L3668-L3673), only ordinals at or above `subagent_history_start_ordinal` qualify. A referenced fork cutoff still applies independently. Earlier or unnumbered records cannot establish a usage baseline, attribute a model, complete a turn or refresh quota. Verified copied context is ignored. A boundary alone never establishes an initial zero.
- Require a positive snapshot ordinal, a timestamp at or after the header and identical counts in both observations for input, cached input, cache writes, output, reasoning and total. Require zero cache writes and a positive total equal to input plus output within the normal per-increment limit.
- Apply the existing timestamp, session checkpoint, duplicate and interval checks. A bounded import needs both header and observation inside the account window. Existing files at startup still earn zero live tokens. A partial or unequal first snapshot still establishes a baseline when its running total is valid.

For example, the [fixture](../tests/common/codex.rs) reports 70 input including 20 cached and 10 output including 3 reasoning. The four disjoint series increase by 50, 20, 7 and 3. The independent total increases by 80. The [watch test](../tests/live/watch.rs) checks a copied file and a subsequent increment after restart. The [history tests](../tests/history/codex.rs) cover ambiguous roots and the account boundary.

### Quotas

The optional [Codex snapshot reader](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/protocol.rs) accepts the `codex` pool and the synthetic compatibility aliases `codex_spark` and `codex-spark`. It maps primary and secondary slots to `primary`, `secondary`, `spark_primary` and `spark_secondary`. The supported durations are 60, 300, 1,440 and 10,080 minutes. Input must include a timestamp, a known pool, a valid reset and a nonnegative used percentage. Usage of 100% or above means zero remaining. Order by the full RFC 3339 observation time, including fractional seconds. Export timestamps and calculate freshness in whole seconds. A newer valid snapshot can revise the estimated reset in either direction. Older readings cannot replace it. The initial scan establishes quota health. After that, the last eligible Codex row determines health regardless of polling boundaries. A rejected slot fails its row even if another slot advances. A later accepted row restores health. Ignored readings leave the previous check unchanged. Every rejection still counts. Later file discoveries can refresh readings without replacing the last live health check. Conflicting and malformed rows in those files still count as rejections. Inherited quota rows in unresolved forks and rows at or before a paginated fork cutoff cannot update quota. Freshness expires at the earlier of reset and TTL. Unknown pools and unsupported windows do not become labels. The live readings are in memory and resume on a new observation.

**Concurrent Codex sessions.** Codex [timestamps rows in each rollout](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/rollout/src/recorder.rs#L1986-L2009). A watched root has no guaranteed append order across files. Check each slot against the latest valid reading in that file, then publish the newest observation across files. An append that advances one file but trails the account updates only that file’s ordering boundary. It leaves the account value, timestamp, expiry, health and rejection count unchanged. Exact repeats are harmless. A live regression within a file or conflicting values at the same comparison timestamp count as `out_of_order` for each affected slot.

For example, if file A reports 64% remaining at 12:00:15 and file B advances from 12:00:00 to 12:00:10, keep A’s 64%. A subsequent 12:00:09 append to B is a regression. A new file generation starts its own ordering history while preserving the newest account reading. These checks keep at most four readings per watched Codex file in memory. Restarting the exporter clears them along with the quota gauges. The explicit single-file reader retains strict ordering.

The optional [Claude Code status line](https://code.claude.com/docs/en/statusline#rate-limit-usage) supplies `rate_limits.five_hour` and `rate_limits.seven_day` independently after a subscriber response. Use the source keys as buckets with windows `five_hour` and `weekly` respectively. Each requires `used_percentage` from 0 through 100 and `resets_at` in Unix seconds. Remaining is (100 − used percentage) / 100. Require a future reset within the window plus 60 seconds of clock tolerance. Ignore spend limits, context utilization and account fields.

Claude supplies no provider observation timestamp. The helper timestamps a changed percentage or reset locally. An omitted or identical window keeps its previous timestamp, including across restarts. A repaint cannot keep a stale reading alive. This may hide unchanged capacity after TTL even when it remains accurate. A different cached reading from another session can appear newer. Use a [single trusted feed](preview.md#claude-code-quota) per local profile. The earlier of TTL and reset removes the remaining ratio, reset, duration and exhaustion gauges while retaining age evidence and zero availability.

A missing or unreadable snapshot sets quota feature health to zero. A malformed snapshot counts one rejection per observed change. Last valid windows still expire on schedule. Health describes the file check and availability describes each window's freshness. Token health remains independent.

Every series uses the same identity. `scope` is a configured non-identifying alias, `bucket` distinguishes independent limits, and `window` is a bounded duration alias based on provider evidence. Use `local` for a single local scope. Omit ambiguous account-specific readings. Keep a shared quota once per account and bucket, even with multiple reporting machines. Never sum percentages across replicas.

| Example | Kind | Source and meaning |
| --- | --- | --- |
| `ai_quota_remaining_ratio{agent="agy",scope="local",bucket="gemini-weekly",window="weekly"} 0.35` | G | Fresh fraction remaining, from 0 through 1 |
| `ai_quota_reset_timestamp_seconds{agent="agy",scope="local",bucket="gemini-weekly",window="weekly"} 1800000000` | G | Next known provider reset |
| `ai_quota_window_duration_seconds{agent="agy",scope="local",bucket="gemini-weekly",window="weekly"} 604800` | G | Explicit window length. Never assume the first bucket is a five-hour window |
| `ai_quota_last_observation_timestamp_seconds{agent="agy",scope="local",bucket="gemini-weekly",window="weekly"} 1799996400` | G | Time of last valid observation, independent of scrape time |
| `ai_quota_available{agent="agy",scope="local",bucket="gemini-weekly",window="weekly"} 1` | G | 1 for a fresh usable reading, 0 when stale or unavailable for a known bucket |
| `ai_quota_exhausted{agent="agy",scope="local",bucket="gemini-weekly",window="weekly"} 0` | G | 1 for confirmed exhaustion, 0 for known remaining capacity. Omit on expiry |
| `ai_quota_disabled{agent="agy",scope="local",bucket="3p-5h",window="five_hour"} 1` | G | Last known applicability. 1 when explicitly disabled, 0 when a usable balance was supplied. Omit for an unknown balance |
| `ai_quota_remaining_units{agent="agy",scope="local",bucket="3p-weekly",window="weekly",unit="unspecified"} 12.5` | G | Fresh absolute remainder in the provider’s own units. No inferred currency, percentage or limit |
| `ai_quota_limit_units{agent="generic",scope="local",bucket="pool_b",window="weekly",unit="credits"} 200` | G | Confirmed ceiling in the same bounded unit |

Keep reset time out of labels. Expire readings on the earlier of the reset boundary and the configured freshness deadline. Compute a ratio from absolute units only with a known positive matching denominator. Keep independent model, shared and purchased pools separate. Test four buckets across two window values, including a weekly primary, stale data, a temporary dip and a subsequent reset.

#### OpenCode Go

The optional [capture helper](preview.md#opencode-go-quota) accepts a [Go response](https://opencode.ai/docs/console/go/#usage). Rolling, weekly and monthly used percentages must be whole numbers in 0–100. Require `ok` below 100 and `rate-limited` at 100. Validate each reset and status independently. A partial response updates valid meters atomically, retains any prior reading for rejected meters and exits nonzero. Only percentages, reset seconds and observation times enter the private file. A newer trusted response time renews even an identical exhausted meter. Capture requires the response time. An expired response cannot restore availability. The five-hour and weekly durations follow the [Go limit definitions](https://opencode.ai/docs/console/go/#usage). The reader assumes reset deadlines at most one window ahead, allowing a minute for clock skew and at most 31 days for monthly. A ChatGPT sign-in supplies no Go evidence. With no explicit feed, quota is unknown and the quota feature is disabled for the database reader.

For example, 30% used gives `ai_quota_remaining_ratio{agent="opencode",bucket="go_rolling",scope="local",window="five_hour"} 0.7` and an OTLP gauge of the same name and attributes with unit `1`. The other buckets are `go_weekly` / `weekly` and `go_monthly` / `monthly`. The duration gauge supplies 18,000 and 604,800 seconds for the first two. Omit monthly duration because the billing cycle start is unknown. Each meter expires at its reset or TTL, whichever comes first. No cost, token count or database route determines the reading.

#### Antigravity quota

The [status line helper](preview.md#antigravity-cli-quota) reads the top-level [quota map](https://antigravity.google/docs/cli/statusline/). Google documents the fields and a `gemini-weekly` example. The four exact keys and duration mappings below follow [observed CLI payloads](https://agy-powerline.com/docs/payload/). These are format assumptions subject to version qualification. Unknown keys never become labels. A shared bucket appears once regardless of how many models use it. Keep third-party pools under `agent="agy"`, separate from a Claude Code subscription.

| Bucket keys | Window | Duration |
| --- | --- | --- |
| `gemini-5h`, `3p-5h` | `five_hour` | 18,000 seconds |
| `gemini-weekly`, `3p-weekly` | `weekly` | 604,800 seconds |

- Use `remaining_fraction` directly in [0, 1]. An explicit zero means exhaustion. A nonnegative `remaining_amount` up to 2⁵³ − 1 supplies only an absolute gauge. Its scale is unspecified. Both forms together are ambiguous and fail capture.
- A disabled bucket suppresses any old balance. Its availability is zero and the last disabled state remains visible after expiry. A present bucket without either value also withdraws the balance, with unknown exhaustion. An omitted bucket keeps its previous expiry. [Upstream release notes](https://github.com/google-antigravity/antigravity-cli/releases) describe older clients representing missing amounts as zero. Use a version with the omission fix.
- Prefer RFC 3339 `reset_time`. When only `reset_in_seconds` is present, anchor the countdown to local capture time. A zero countdown without an absolute reset or an elapsed absolute reset expires only that bucket. Keep the first known deadline across positive countdown repaints at an unchanged balance. An explicit new absolute deadline or changed balance can refresh the window. A countdown-only rollover at an identical balance may remain stale until the next change. A reported balance with neither reset field clears a previous deadline and uses TTL alone, even at an unchanged balance. Identical repeats without a reset retain that observation time. Omitting the entire bucket leaves it unchanged.
- Observations expire at the earlier of reset and TTL. Keep enabled and disabled status distinct from freshness. File failures affect quota feature health independently of token health. Use one trusted status feed per account because the CLI supplies no cross-session ordering timestamp.

#### Forecast recording

| Example | Kind | Source and meaning |
| --- | --- | --- |
| `ai_forecast_recorder_up 1` | G | Exporter [forecast recorder](forecast.md) accepts writes. A write failure or the 4 MiB cap changes it to 0 until restart. Omit when recording is off |

The raw scrape above corresponds to OTLP `ai_forecast_recorder_up`, Gauge, unit `1`, integer value 1 and no point attributes. The [stack exercise](../examples/README.md) checks both states on Grafana panel 34, Prometheus and decoded OTLP HTTP and gRPC. This reports writer health only. Check observation timestamps for freshness. If recording stops, check disk space, stop the exporter, archive the protected observations and restart. Token and quota measurement continue independently.

### Agent activity, versions and capabilities

| Example | Kind | Source and meaning |
| --- | --- | --- |
| `ai_agent_build_info{agent="claude",version="2.1.346"} 1` | G | Detected CLI release. Sanitize the version and omit path or build metadata |
| `ai_collector_capability{agent="agy",feature="tokens"} 1` | G | Verified support for this version and mode. Use 0 for known unsupported. Omit for unknown |
| `ai_collector_feature_enabled{agent="agy",feature="tokens"} 1` | G | Operator enabled collection of this feature |
| `ai_collector_feature_up{agent="agy",feature="tokens"} 1` | G | Most recent collection check succeeded. Omit before the first check and when disabled |
| `ai_collector_feature_up{agent="opencode",feature="schema"} 1` | G | Last schema check found both required tables and columns. Zero indicates an unsupported layout. Use `ai_collector_up` for current access and `feature="tokens"` for parsing |
| `ai_sessions_started_total{agent="claude"} 3` | C | Live start events with stable session identity |
| `ai_sessions_active{agent="agy"} 2` | G | Currently open sessions with reliable lifecycle evidence |
| `ai_turns_total{agent="codex"} 9` | C | Completed turns. One turn can contain several model requests |

The Codex reader counts a non-fork session metadata start once and accepts `task_complete` and `turn_complete` with stable turn IDs. Replay keys are private and session-scoped. Only numeric three-part CLI versions are admitted, at most eight distinct values per process. Capability 1 records positive evidence from a recognized observation. Feature enablement follows the configuration, and feature health describes the last check. Selecting a native mapping makes it the sole token writer for its agent. Missing or unsupported fields remain absent.

For native input, a rejected point on a mapped instrument sets both `tokens` and `native_otlp` health to zero, even when the batch also contains valid points. Valid points still contribute. A subsequent batch with fresh credit and no mapped rejections restores health. Unrelated instruments and duplicate-only retries leave health unchanged. Capability evidence survives a failed check.

Use a fixed feature list covering discovery, tokens, cache, reasoning, model, account attribution, quota, context, sessions, turns, tools, subagents, history and native OTLP. A collector can successfully process tokens while quota collection fails. Live billing identity is unknown, represented by disabled `account_attribution`. A configured local quota profile does not identify a payer for live tokens. A quiet but healthy reader stays up. When Codex input becomes readable again, previously observed session and turn checks recover without a new event. Quota retains its last validation status across the outage. Freshness is reported separately. Do not infer open sessions from the number of files.

### Reader health and accounting quality

| Example | Kind | Exporter observation |
| --- | --- | --- |
| `ai_collector_up{agent="claude"} 1` | G | Last reader check succeeded |
| `ai_collector_last_success_timestamp_seconds{agent="claude"} 1799996400` | G | Last successful check, including quiet scans |
| `ai_collector_last_event_timestamp_seconds{agent="claude"} 1799900000` | G | Latest accepted live source event time |
| `ai_collector_files_discovered{agent="claude"} 12` | G | Eligible files found on last completed discovery |
| `ai_collector_files_tracked{agent="claude"} 10` | G | Files with active checkpoint state |
| `ai_collector_records_processed_total{agent="claude"} 100` | C | Source records examined, including exclusions |
| `ai_collector_parse_errors_total{agent="claude",reason="schema"} 1` | C | Invalid complete records by bounded error class |
| `ai_collector_duplicates_suppressed_total{agent="claude"} 8` | C | Identified repeats removed before accounting |
| `ai_collector_unclassified_records_total{agent="codex"} 1` | C | Records with unallocated usage |
| `ai_collector_quota_rejections_total{agent="codex",reason="unknown_bucket"} 1` | C | Invalid or unrecognized local quota observation. Other bounded reasons are `schema`, `timestamp`, `unsupported_window`, `invalid_value`, `missing_window` and `out_of_order` |
| `ai_collector_unknown_models_total{agent="agy"} 2` | C | Observations with missing or unmapped model |
| `ai_collector_accounting_discrepancies_total{agent="codex"} 1` | C | File records excluded from accounting, aggregated across the reasons below |
| `ai_collector_accounting_exclusions_total{agent="codex",reason="counter_regression"} 1` | C | Breakdown of the same records by one bounded reason per record. Absent until observed |
| `ai_collector_scan_duration_seconds{agent="agy"} 0.04` | H | Duration of one scan |

The discrepancy counter is the sum of the exclusion reasons for an agent. Choose one representation per query. Counts cover processed records, including initial scans and activity metadata, and reset at process start. They cannot quantify lost tokens. Exact repeats, schema errors and quota rejections have separate counters. A single row can have a valid token delta and two rejected quota windows. Before this change, both rejected windows also incremented discrepancies.

| Accounting reason | What the reader observed |
| --- | --- |
| `conflicting_evidence` | A previously seen identity had different model or usage evidence. The original credit stands |
| `counter_regression` | A cumulative quantity decreased |
| `invalid_total` | An impossible subtotal, negative remainder, unrepresentable count or oversized increment |
| `out_of_order` | A changed snapshot or model context preceded a trusted timestamp |
| `future_timestamp` | A token or model timestamp exceeded the live clock allowance |
| `ambiguous_inheritance` | A fork or inherited record lacked a verified child boundary |
| `session_mismatch` | A file switched to a different session identity |
| `missing_identity` | A required request, message, conversation, session or turn identifier was missing or unusable |
| `unsuccessful_result` | A headless result lacked a successful completion status |

A missing identity prevents reliable attribution to an event. Billing account attribution remains a separate, unsupported live capability. These reason values are fixed by the exporter. No source identifiers become labels.

### Exporter and transport health

A point is one numeric or histogram data point. Keep request, point and retry counts distinct. An OTLP acknowledgment proves receiver acceptance only. For Prometheus pull, check scrape health and backend samples separately. Avoid feeding self-observations back into agent accounting.

| Example | Kind | Exporter observation |
| --- | --- | --- |
| `ai_exporter_build_info{version="0.1.0"} 1` | G | Running exporter version |
| `ai_exporter_start_time_seconds 1799900000` | G | Process start time |
| `ai_exporter_metrics_received_total{source="otlp"} 90` | C | Incoming points before validation |
| `ai_exporter_metrics_rejected_total{source="otlp",reason="invalid"} 1` | C | Points from a recognized instrument refused for shape, limits or interval validation |
| `ai_exporter_metrics_rejected_total{source="otlp",reason="unmapped"} 1` | C | Points outside the selected mapping, including reflected exporter instruments |
| `ai_exporter_metrics_sent_total{destination="lab"} 80` | C | Points acknowledged by a push destination, excluding partial rejections |
| `ai_exporter_metrics_dropped_total{destination="lab",reason="queue_full"} 2` | C | Discarded permanently after local acceptance |
| `ai_exporter_export_duration_seconds{destination="lab"} 0.13` | H | One push attempt |
| `ai_exporter_export_errors_total{destination="lab",reason="timeout"} 1` | C | Failed or partially rejected push attempts |
| `ai_exporter_export_retries_total{destination="lab"} 1` | C | Additional delivery attempts |
| `ai_exporter_queue_size{destination="lab"} 8` | G | Buffered points awaiting delivery |
| `ai_exporter_queue_capacity{destination="lab"} 1000` | G | Configured queue limit in points |
| `ai_exporter_snapshot_points{destination="lab"} 37` | G | Points in the most recent attempted snapshot, including failed queue admissions. Each push observes the previous measurement |
| `ai_exporter_last_success_timestamp_seconds{destination="lab"} 1799996400` | G | Last fully acknowledged push |
| `ai_otlp_receiver_requests_total{transport="grpc"} 10` | C | Incoming HTTP/protobuf or gRPC export requests |
| `ai_otlp_duplicate_points_total{transport="grpc"} 1` | C | Identified replayed points |
| `ai_otlp_out_of_order_points_total{transport="grpc"} 2` | C | Older points received after newer ones |
| `ai_otlp_interval_gaps_total{transport="http"} 1` | C | New accepted interval starts after the end of the prior interval. Missing volume is unknown |
| `ai_otlp_temporality_conversions_total{direction="delta_to_cumulative"} 8` | C | Converted points by direction |

Use the receiver rejection series with `source="otlp"` for OTLP rejection totals. Record a downstream partial rejection as a destination error and count permanently rejected points as drops. Do not retry accepted points. Count ambiguous delivery separately from confirmed loss.

## Conditional and later measurements

Expose request timing and context during the preview only when the source supports them. Cost and sync measurements follow their v0.1 subsystems. Deeper execution, tool and code activity can follow in [v0.2](v0.2.md). Gate each family on the relevant capability. Do not enable log or trace capture merely to populate a panel.

### Request and model performance

Use native metrics or sanitized execution evidence. Separate one logical model request from its retry attempts. Require measured boundaries for duration and streaming data. Never infer latency from file modification times.

| Example | Kind | Meaning |
| --- | --- | --- |
| `ai_requests_total{agent="codex",model="demo"} 10` | C | Finished requests across all outcomes. Also supplies per-model request counts |
| `ai_request_errors_total{agent="codex",model="demo",reason="timeout"} 1` | C | Terminal failures by bounded class |
| `ai_request_retries_total{agent="codex",model="demo"} 2` | C | Additional attempts |
| `ai_request_cancellations_total{agent="codex",model="demo"} 1` | C | Explicit cancellations |
| `ai_rate_limit_events_total{agent="codex",model="demo"} 1` | C | Observed throttling events, including retried attempts |
| `ai_requests_in_flight{agent="codex",model="demo"} 2` | G | Started requests awaiting a terminal event |
| `ai_request_duration_seconds{agent="codex",model="demo"} 4.5` | H | Logical request elapsed time including retries |
| `ai_time_to_first_chunk_seconds{agent="codex",model="demo"} 0.8` | H | Request start to first received streaming chunk |
| `ai_request_backoff_seconds_total{agent="codex",model="demo"} 3` | C | Observed delay between attempts |
| `ai_tokens_per_request{agent="codex",model="demo"} 1080` | H | Complete request total in tokens |
| `ai_tokens_per_turn{agent="codex",model="demo"} 2160` | H | Complete turn total in tokens |
| `ai_model_switches_total{agent="agy"} 2` | C | Explicit changes within a session |
| `ai_model_fallbacks_total{agent="agy"} 1` | C | Confirmed fallback events |

### Context and sessions

The source build implements [Claude Code context gauges and native active time](sessions.md). The examples below also include planned signals. The four implemented gauges use `agent="claude"` and bounded `model`. They share the busiest fresh full window. The sampled session clock is available through the private report, separate from the proposed finished-session histogram.

Use supported status snapshots and lifecycle events. For concurrent sessions group by agent and model, select the session with the highest verified utilization and use its values for all four context gauges. Mark the panel as the busiest context. Use a consistent window definition and expire snapshots together. Keep the model's published maximum separate from the effective context available to a session.

| Example | Kind | Meaning |
| --- | --- | --- |
| `ai_context_window_tokens{agent="agy",model="demo"} 100000` | G | Effective context limit |
| `ai_context_used_tokens{agent="agy",model="demo"} 65000` | G | Current occupancy |
| `ai_context_remaining_tokens{agent="agy",model="demo"} 35000` | G | Remaining context |
| `ai_context_utilization_ratio{agent="agy",model="demo"} 0.65` | G | Occupancy divided by a known positive limit |
| `ai_model_context_limit_tokens{agent="agy",model="demo"} 200000` | G | Verified model maximum |
| `ai_context_compactions_total{agent="claude"} 3` | C | Completed compactions |
| `ai_context_compaction_duration_seconds{agent="claude"} 2.2` | H | One measured compaction |
| `ai_agent_sessions{agent="agy",state="working"} 2` | G | Sessions by bounded state, including idle, working, tool execution, approval, review, throttling and error |
| `ai_sessions_completed_total{agent="claude"} 6` | C | Confirmed successful session endings |
| `ai_sessions_failed_total{agent="claude"} 1` | C | Confirmed unsuccessful endings |
| `ai_session_duration_seconds{agent="claude"} 420` | H | Elapsed time for a finished session |
| `ai_active_time_seconds_total{agent="claude",type="cli"} 1.25` | C | Provider-recorded active time |
| `ai_waiting_time_seconds_total{agent="agy"} 30` | C | Observed waiting intervals |
| `ai_subagents_started_total{agent="agy"} 4` | C | Distinct child starts |
| `ai_subagents_active{agent="agy"} 1` | G | Children known to be running |

### Tools and code activity

Use approved structured events and native counters. Tool groups are `shell`, `file_read`, `file_write`, `search`, `web`, `mcp`, `subagent` and `other`. MCP measurements are a subset of tool activity. Never include a command, server address, filename or response. Use explicit provider evidence for code activity. Evaluate test and build outcomes only if a source directly reports them.

| Example | Kind | Meaning |
| --- | --- | --- |
| `ai_tool_calls_total{agent="claude",tool="mcp"} 7` | C | Invocations |
| `ai_tool_errors_total{agent="claude",tool="mcp"} 1` | C | Failed invocations |
| `ai_tool_duration_seconds{agent="claude",tool="mcp"} 1.2` | H | Elapsed invocation time |
| `ai_tool_permission_decisions_total{agent="claude",decision="approved"} 2` | C | Approval or denial decisions |
| `ai_mcp_calls_total{agent="claude"} 7` | C | MCP requests, including multiple requests per tool call if applicable |
| `ai_mcp_errors_total{agent="claude"} 1` | C | Failed MCP requests |
| `ai_mcp_request_duration_seconds{agent="claude"} 0.9` | H | Elapsed MCP request time |
| `ai_tool_result_tokens_total{agent="claude",tool="mcp"} 700` | C | Measured result tokens, never added to the main token total |
| `ai_code_lines_added_total{agent="claude"} 42` | C | Lines added |
| `ai_code_lines_removed_total{agent="claude"} 10` | C | Lines removed |
| `ai_commits_created_total{agent="claude"} 1` | C | Reported commits |
| `ai_pull_requests_created_total{agent="claude"} 1` | C | Reported pull requests |
| `ai_code_edit_decisions_total{agent="claude",decision="denied"} 1` | C | Provider-reported edit decisions |

### Pricing and synchronization

| Example | Kind | Source and meaning |
| --- | --- | --- |
| `ai_estimated_cost_usd_total{agent="claude",model="demo",type="input"} 0.02` | C | Live priced usage by non-overlapping billing class using the effective price table |
| `ai_estimated_cache_savings_usd_total{agent="claude",model="demo"} 0.01` | C | Positive modeled cache savings against documented uncached pricing. Omit if the comparison is unavailable or net savings could be negative |
| `ai_unpriced_tokens_total{agent="agy",model="unknown"} 900` | C | Tokens without a valid price |
| `ai_sync_pending_events 6` | G | Events awaiting durable delivery in the accounting outbox |
| `ai_sync_oldest_pending_timestamp_seconds 1799996100` | G | Oldest pending event, omitted for an empty outbox |
| `ai_sync_last_success_timestamp_seconds 1799996400` | G | Last confirmed accounting delivery |
| `ai_sync_reconciliation_discrepancies 1` | G | Outstanding conflicts from the most recent comparison |

Keep historical repricing, credits and actual expenditure in the [accounting reports](accounting.md). Calculate cache utilization, estimated cost per turn, reasoning share and tokens per active hour from aligned populations over the same interval. Hide a derived value when the denominator is zero or unknown, the source lacks a breakdown or the pricing coverage is incomplete.

## Contract checks

For every supported version, compare the exported Prometheus families and decoded OTLP points against the same synthetic observations. Check label sets, units, reset behavior and missing readings. Include one idle source, one failed feature, two same-window quota buckets, a total-only event, an unknown model, one stalled destination and a process restart. Verify independent scopes stay separate. A future machine-readable catalog should generate these tables and test cases from a single source.
