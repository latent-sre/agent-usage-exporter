# Comparing cash flows and usage

An API-equivalent estimate answers what a workload would cost at specified rates. Actual billing comes from a separate operator statement. Neither a model name, an OpenCode cost field nor a zero price establishes a payment. No provider, bank or currency service is contacted.

Use [offline estimates](history.md#offline-estimates) for unit rates. OpenCode requires a bounded `provider` in every rate. Other agents retain their existing agent and model pricing unless you specify a route. For the same agent and model you can price two providers differently on the same date. Overlapping generic and service-specific entries are rejected. An unknown service cannot select a service-specific rate.

For example, append this invented rate to a private copy of the [sample table](../examples/prices.toml).

```toml
[[rates]]
agent = "opencode"
provider = "openai"
model = "gpt-5"
from = 0
until = 4102444800
nano_usd = { input = 2500, cache_read = 500, cache_write = 0, output = 20000, reasoning = 10000 }
```

The [mixed fixture](../examples/README.md#opencode-and-codex) produces 2,600,000 nanodollars ($0.0026) on the first OpenAI step. The other 1,080 OpenRouter and 80 Codex tokens are unpriced. The synthetic live comparison verifies the components independently of the historical sum.

## Statement

Use an owner-only TOML file of at most 64 KiB for exactly one previously configured account alias and one half-open calendar interval. Use opaque line aliases unique within the file. Do not put provider account IDs, invoice details, credentials or names into it. The following sample records $20 in subscription fees, $0 in separate charges, a $0.10 credit and settlement of $19.90.

```toml
version = 1
account = "demo"
currency = "USD"
scope = "local"
zone = "UTC"
since = "2026-03-01"
until = "2026-04-01"

[[entries]]
id = "plan"
kind = "subscription"
nano_usd = 20000000000

[[entries]]
id = "usage"
kind = "charge"
nano_usd = 0

[[entries]]
id = "credit"
kind = "credit"
nano_usd = 100000000

[[entries]]
id = "settled"
kind = "payment"
nano_usd = 19900000000
```

Run `agent-usage-exporter report --account demo --since 2026-03-01 --until 2026-04-01 --statement bill.toml --prices prices.toml` with the original storage and key options. Select `shared` in the file for a fleet or direct PostgreSQL report. Use `local` for SQLite or the local hybrid projection. The statement must cover exactly that selection. A whole-account bill against one incomplete machine would mislead. The operator must verify coverage and avoid overlapping charges. JSON only, without account assignment overrides. The read-only API accepts the same option. Only configure it when its bearer holders are authorized to see cash-flow totals.

Amounts are nonnegative integers in billionths of USD. Missing categories stay null. Net equals charges plus subscriptions less credits when all three are known. Payments are reported independently to avoid counting settled charges twice. Credits can make net negative. The signed difference subtracts net from API-equivalent value only when net and the estimate are known, all counted tokens are priced, and there are no flagged exclusions, conflicts, deletions or unknown times in the checked coverage. The separate `incomplete_events` count also suppresses a difference when a required quantity is absent. For example, pricing 80 recorded Claude output tokens does not establish that its missing input or cache quantities were zero. Explicit zeroes do qualify. An inclusive Codex class with its own price remains comparable. A difference does not prove cash savings. Retain each price and statement file to reproduce a comparison. Removing the flags leaves the ledger untouched.


### Missing initial usage

When a Codex session begins with an unproven nonzero snapshot, a later fully priced increment cannot establish the entire bill. Statement reports count `unresolved_baselines` that could affect the interval. Only a reading strictly before the lower bound rules out earlier activity on time alone. A first reading at or after the end can include usage from within the period. An explicit zero or later verified coverage from zero through that cumulative total clears the gap. For example, an initial 80 followed by 100 leaves only 20 observed tokens until an earlier copy supplies the first 80. The difference is withheld until then. A missing date can also affect the interval.

Each source checkpoint retains up to 16 normalized baseline references. Older checkpoints and additional baselines without detailed evidence conservatively withhold the comparison. Rebuild in a separate empty ledger from the original inputs to reassess them. A store with no scanner evidence or with hybrid receipts also withholds the difference because receipts omit sender exclusions. Recorded amounts and partial estimates stay separate and visible.

Unfinished OpenCode steps also withhold the comparison. The historical checkpoint retains up to 512 private keyed references per source. A matching completed observation or an accepted ledger credit from a copy can resolve a pending step. A disappearing source row cannot. The `unsettled_usage` flag is independent of cumulative unfinished examinations. Older checkpoints lacking these references and tracking overflow require a fresh reconciliation once the source settles.

A conflict can dispute the date itself. For statement comparison the account-wide `disputed_or_undated_suppressions` count covers all unresolved conflicts and any deletion lacking a date. A positive count withholds the difference even when the selected revision appears outside the period. The ordinary report retains its date-filtered conflict and deletion counts.

The comparison also requires a complete scan of each recorded input. A trailing JSON value without a newline sets `all_scans_complete` to false even when no rows were consumed. Reimport after the writer finishes the row. An interrupted multi-page scan must finish as well. Earlier checkpoints need another import to establish this evidence. If a replacement file loses an unread tail, rebuild separately from retained originals and verify the gap before relying on a difference. Only explicitly selected inputs are covered. This check cannot prove a missing file or unobserved provider session never existed.

The `uncertain_intervals` count covers Codex deltas with unknown starts or intervals crossing the beginning or end of the statement. For example, a March 7 to March 9 increase may include usage on March 8. The daily usage report still groups by the final observation. A statement comparison for March 8 stays unavailable. Statement queries also examine later observations for this reason. This can cost more than a date-only query. Retained older Codex facts lack the new start time. Upgrade all peers together and replay originals into an independent ledger to reassess historical statements.
