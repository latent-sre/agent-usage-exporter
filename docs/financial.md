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

Run `agent-usage-exporter report --account demo --since 2026-03-01 --until 2026-04-01 --statement bill.toml --prices prices.toml` with the original storage and key options. Select `shared` in the file for a fleet or direct PostgreSQL report. Use `local` for SQLite or the local hybrid projection. The statement must cover exactly that selection. A whole-account bill against one incomplete machine would mislead. The operator must verify coverage and avoid overlapping charges. JSON only, without account assignment overrides. The read-only API accepts the same option. Only configure it when all bearer holders are authorized to see cash-flow totals. Both commands reject `--today` with a statement. The API validates and loads it once before binding. Restart to replace it. A scope, zone or date mismatch omits the financial block on the API and fails the CLI report. If the extra checks take over 1.5 seconds, fail or exceed the response limit, the API retries usage alone with its regular five-second budget.

Amounts are nonnegative integers in billionths of USD. Missing categories stay null. Net equals charges plus subscriptions less credits when all three are known. Payments are reported independently to avoid counting settled charges twice. Credits can make net negative. The signed difference subtracts net from API-equivalent value only when net and the estimate are known, all counted tokens are priced, and there are no flagged exclusions, conflicts, deletions or unknown times in the checked coverage. The separate `incomplete_events` count also suppresses a difference when a required quantity is absent. For example, pricing 80 recorded Claude output tokens does not establish that its missing input or cache quantities were zero. Explicit zeroes do qualify. An inclusive Codex class with its own price remains comparable. A difference does not prove cash savings. Retain each price and statement file to reproduce a comparison. Removing the flags disables comparisons. The ledger still contains v0.2 fields. [Rollback requires pre-upgrade backups](history.md#upgrading-history).


### Missing initial usage

When a Codex session begins with an unproven nonzero snapshot, a later fully priced increment cannot establish the entire bill. Statement reports count `unresolved_baselines` that could affect the interval. Only a reading strictly before the lower bound rules out earlier activity on time alone. A first reading at or after the end can include usage from within the period. An explicit zero or later verified coverage from zero through that cumulative total clears the gap. For example, an initial 80 followed by 100 leaves only 20 observed tokens until an earlier copy supplies the first 80. The difference is withheld until then. A missing date can also affect the interval.

Each source checkpoint retains up to 16 normalized baseline references. Older checkpoints and additional baselines without detailed evidence conservatively withhold the comparison. Rebuild in a separate empty ledger from the original inputs to reassess them. A store with no scanner evidence or with hybrid receipts also withholds the difference because receipts omit sender exclusions. Recorded amounts and partial estimates stay separate and visible.

Unfinished OpenCode steps also withhold the comparison. The historical checkpoint retains up to 512 private keyed references per source. A matching completed observation or an accepted ledger credit from a copy can resolve a pending step. A disappearing source row cannot. A pending step created at or after the upper bound cannot affect this period. The `unsettled_usage` flag is independent of cumulative unfinished examinations. Older checkpoints lacking these references and tracking overflow require a fresh reconciliation once the source settles.

A conflict can dispute the date itself. For statement comparison `disputed_or_undated_suppressions` checks every alternative at the disputed revision. A dispute entirely outside the period is excluded when all alternatives have known dates and no overlapping interval. Undated deletions remain unresolved. A positive count withholds the difference even when the selected revision appears outside the period. The ordinary report retains its date-filtered conflict and deletion counts.

The statement period must have ended. Every recorded source needs a complete scan **started at or after** the exclusive end and covering the selected dates. Idle and empty passes also save the start time. Check `period_ended`, `scans_after_period` and `comparison_gaps`. A verified empty month with zero charges and credits and a $20 subscription gives −20,000,000,000 nanodollars. A [31-day synthetic month](../tests/history/statement.rs) prices 31 × (400 × 2,500 + 600 × 250 + 80 × 12,500) at 66,650,000 nanodollars. Subtracting the same subscription gives −19,933,350,000. A trailing JSON value without a newline sets `all_scans_complete` to false even when no rows were consumed. Reimport after the writer finishes the row. An interrupted multi-page scan must finish as well. Earlier checkpoints need another import to establish this evidence. If a replacement file loses an unread tail, rebuild separately from retained originals and verify the gap before relying on a difference. Only explicitly selected inputs are covered. This check cannot prove a missing file or unobserved provider session never existed.

The `uncertain_intervals` count includes Codex deltas and OpenCode creation-to-completion intervals crossing either boundary. Usage remains grouped by completion. For a fully priced crossing with one rate valid throughout, the lower bound excludes the entire uncertain amount and the upper bound includes it. Both subtract net and the point difference remains null. See `difference_min_nano_usd` and `difference_max_nano_usd`. Statement checks page through later observations to catch increments that began inside the period.

An unknown start, price change within the interval, unpriced prefix or missing quantity cannot establish both bounds. The comparison also stays unavailable for invalid or ambiguous rows with no reliable time limits and for a lost unread tail. These gaps cannot be assigned to a month from cumulative counts. Inspect `comparison_gaps` and reconcile retained originals in a separate store. An old ledger can lack start evidence even after the format upgrade.
