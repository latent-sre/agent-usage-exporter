# Comparing cash flows and usage

An API-equivalent estimate answers what a workload would cost at specified rates. Actual billing comes from a separate operator statement. Neither a model name, an OpenCode cost field nor a zero price establishes a payment. No provider, bank or currency service is contacted.

Follow [offline estimates](history.md#offline-estimates) for pricing rules and the sample OpenCode rate. The [mixed fixture](../examples/README.md#opencode-and-codex) produces 2,600,000 nanodollars ($0.0026) on the first OpenAI step. The other 1,080 OpenRouter and 80 Codex tokens are unpriced. The synthetic live comparison verifies the components independently of the historical sum.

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

Run `agent-usage-exporter report --account demo --since 2026-03-01 --until 2026-04-01 --statement bill.toml --prices prices.toml` with the original storage and key options. Select `shared` in the file for a fleet or direct PostgreSQL report. Use `local` for SQLite or the local hybrid projection. The statement must cover exactly that selection. A whole-account bill against one incomplete machine would mislead. The operator must verify coverage and avoid overlapping charges. Use JSON output and omit account assignment overrides. The read-only API accepts the same option. Only configure it when all bearer holders are authorized to see cash-flow totals. Both commands reject `--today` with a statement. The API validates and loads it once before binding. Restart to replace it. A scope, zone or date mismatch omits the financial block on the API and fails the CLI report. If the extra checks take over 1.5 seconds, fail or exceed the response limit, the API retries usage alone with its regular five-second budget.

Amounts are nonnegative integers in billionths of USD. Missing categories stay null. Net equals charges plus subscriptions less credits when all three are known. Payments are reported independently to avoid counting settled charges twice. Credits can make net negative. The signed difference subtracts net from API-equivalent value only when net and the estimate are known, all counted tokens are priced, and there are no flagged exclusions, conflicts, deletions or unknown times in the checked coverage. The separate `incomplete_events` count also suppresses a difference when a required quantity is absent. For example, pricing 80 recorded Claude output tokens does not establish that its missing input or cache quantities were zero. Explicit zeroes do qualify. An inclusive Codex class with its own price remains comparable. The report identifies statement amounts as observed on the operator input, API-equivalent value as estimated and the comparison as calculated. This is an operator-provided record without independent invoice verification. For a positive net amount with a single defensible estimate, `estimate_to_net_ratio` gives the estimated value divided by net. Otherwise the ratio is null. The [synthetic $3,000 estimate on a $200 plan](../tests/history/statement.rs) gives 15×. The difference of $2,800 does not establish cash savings.

Retain the statement, price file, ledger, correlation key and reporting options. The report includes `pricing_version`, `statement_version` and a `statement_fingerprint` keyed to the selected account. Compare fingerprints only within the same scope and key. Any byte change in the statement, including a comment, changes this reference. Keep it private. A fingerprint cannot reconstruct a discarded file. Removing the flags disables comparisons. The ledger still contains v0.2 fields. [Rollback requires pre-upgrade backups](history.md#upgrading-history).

### Check a closed period locally

Confirm the authorized account, installation coverage, time zone and exclusive end against the original bill. Record explicit zeroes only for categories you have verified. Keep the normalized statement, effective rates and source files private. Use the same storage and key options as the import. In Bash with Python 3 and a checkout of this revision, use the following example for the March statement above.

```sh
set -o pipefail
agent-usage-exporter report --daily --account demo --zone UTC \
  --since 2026-03-01 --until 2026-04-01 --statement bill.toml --prices prices.toml |
  python3 examples/check-reports.py
```

The [offline check](../examples/check-reports.py) reads one report on standard input and prints a verdict without amounts or fingerprints. Exit 0 requires the group quantities and estimate to add up, the cash flows to reconcile without counting payments again, and a supported point comparison. Exit 2 means a range or a withheld comparison. Inspect the [comparison gaps](#comparison-gaps) privately. Exit 1 means inconsistent or invalid input. Arithmetic alone cannot establish that the inputs match the actual bill.

For an independent check, total each of the four categories from the original statement. Compare those totals to the unfiltered JSON, check sampled quantities against the applicable rate sheets and reconcile missing sessions and gaps. With the [31-day synthetic usage](../tests/history/statement.rs) and the **credited statement above**, expect 33,480 tokens, an estimate of 66,650,000 nanodollars and a net of $19.90. The difference is −19,833,350,000 nanodollars. The $19.90 payment has no effect on that result. Repeat the import and report with unchanged inputs and check that the usage, estimate, statement fingerprint and comparison stay fixed. Record the build, period, coverage and result locally. Share only a redacted verdict if needed.

### Missing initial usage

When a Codex session begins with an unproven nonzero snapshot, a later fully priced increment cannot establish the entire bill. Statement reports count `unresolved_baselines` that could affect the interval. Only a reading strictly before the lower bound rules out earlier activity on time alone. A first reading at or after the end can include usage from within the period. An explicit zero or later verified coverage from zero through that cumulative total clears the gap. For example, an initial 80 followed by 100 leaves only 20 observed tokens until an earlier copy supplies the first 80. The difference is withheld until then. A missing date can also affect the interval.

A change between sparse cumulative snapshots can lack any comparable counters. For example, a total of zero followed by only 40 input and 10 output tokens cannot establish an increment. This creates an unresolved baseline. The same applies when one comparable counter holds steady but the other becomes newly visible. An explicitly zero endpoint remains zero. A retained copy proving both parent counters began at zero and ending at the same session, counters and observation time can supply those 50 tokens once. The [statement regressions](../tests/history/statement.rs) price that recovered observation at 60 nanodollars on SQLite and PostgreSQL.

Each source checkpoint retains up to 16 normalized baseline references. Older checkpoints and additional baselines without detailed evidence conservatively withhold the comparison. Rebuild in a separate empty ledger from the original inputs to reassess them. A scope with no scanner evidence, hybrid deliveries or a ledger migration also withholds the difference. Deliveries and migrations omit the original scanner exclusions. A successful migration records one local receipt per destination scope. A later scan of an unrelated source cannot clear it. To reconcile, replay the original inputs in a fresh ledger and verify coverage, corrections and suppressions before comparing. Older migrations without receipts cannot be identified retroactively. Rebuild those scopes from retained inputs before relying on a comparison. Recorded amounts and partial estimates stay separate and visible.

Unfinished OpenCode steps also withhold the comparison. The historical checkpoint retains up to 512 private keyed references per source. Matching requires both the keyed assistant ID and its creation millisecond. [OpenCode writes that timestamp](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/core/src/session/projector.ts#L568-L575) when an assistant is updated. A completion from a copy can resolve the same step, while an earlier incarnation with the same ID or a disappearing source row leaves the step pending. History rejects completions before creation. Compatible whole-second historical facts can gain precision on replay. Legacy pending records without exact creation evidence still require reconciliation. A pending step created at or after the upper bound cannot affect this period. The `unsettled_usage` flag is independent of cumulative unfinished examinations. Older checkpoints lacking these references and tracking overflow require a fresh reconciliation once the source settles.

A conflict can dispute the date itself. For statement comparison `disputed_or_undated_suppressions` checks every alternative at the disputed revision. A dispute entirely outside the period is excluded when all alternatives have known dates and no overlapping interval. Undated deletions remain unresolved. A positive count withholds the difference even when the selected revision appears outside the period. The ordinary report retains its date-filtered conflict and deletion counts.

The statement period must have ended. Every active source needs a complete scan **started at or after** the exclusive end and covering the selected dates. Idle and empty passes also save the start time. Check `period_ended`, `scans_after_period` and `comparison_gaps`. A verified empty month shows an estimate of 0. With zero charges and credits and a $20 subscription the difference is −20,000,000,000 nanodollars. A [31-day synthetic month](../tests/history/statement.rs) prices 31 × (400 × 2,500 + 600 × 250 + 80 × 12,500) at 66,650,000 nanodollars. Subtracting the same subscription gives −19,933,350,000. A trailing JSON value without a newline sets `all_scans_complete` to false even when no rows were consumed. Reimport after the writer finishes the row. An interrupted multi-page scan must finish as well. Earlier checkpoints need another import to establish this evidence. If a replacement file loses an unread tail, rebuild separately from retained originals and verify the gap before relying on a difference. Only explicitly selected inputs are covered. This check cannot prove a missing file or unobserved provider session never existed.

The `uncertain_intervals` count includes Codex deltas, [Claude fragment times](history.md) and OpenCode creation-to-completion intervals crossing either boundary. Usage remains grouped by completion. For a corrected Codex quantity, a compatible replay of its original observation can still widen the possible interval. The corrected quantity and reservation stay fixed. For a fully priced crossing with one rate valid throughout, the lower bound excludes the entire uncertain amount and the upper bound includes it. Both subtract net and the point difference remains null. See `difference_min_nano_usd` and `difference_max_nano_usd`. Statement checks page through later observations to catch increments that began inside the period.

Lifetime source diagnostics include observations excluded by import bounds. When those bounds cover the statement period, an excluded observation known to lie entirely outside the bounds does not block the comparison. For example, a February OpenCode step excluded at the start of March cannot affect March. An excluded step crossing from March into April still blocks the comparison. Earlier checkpoints may lack the evidence to make this distinction.

An unknown start, price change within the interval, unpriced prefix or missing quantity cannot establish both bounds. Even for usage entirely inside the statement, a single applicable rate must cover the whole interval. For example, a March 2–20 increment with a March 10 price change retains its ordinary completion-time estimate but withholds the statement difference, range and ratio. The comparison also stays unavailable for invalid or ambiguous rows with no reliable time limits and for a lost unread tail. These gaps cannot be assigned to a month from cumulative counts. Inspect `comparison_gaps` and reconcile retained originals in a separate store. An old ledger can lack start evidence even after the format upgrade.

### Retiring an input

A missing file alone cannot establish when it stopped producing usage. If a transcript was removed or a machine was decommissioned, first confirm independently that **all usage was imported and no more was produced after the final complete scan**. Otherwise recover the original data before trusting later comparisons.

Use the original account, installation, profile, key, storage, exact file selection and any import bounds. For a recursively discovered file, supply its individual path. No read of the original file is required. For example, preview a retired input by running the following command.

```sh
agent-usage-exporter retire-source --account demo --claude old.jsonl
```

Check the agent, examined count and `effective_at` (the start of the last complete scan in Unix seconds). Repeat the command with `--apply --confirm` followed by the returned `confirmation` to attest to that checkpoint. A changed checkpoint invalidates the preview. This is a local operator action on the selected store. Hybrid receipts do not carry source status.

For periods starting at or after that instant, the report counts the input under `retired_sources` and skips only its freshness and date-coverage checks. Earlier periods still require coverage through their end. At least one other input must establish current coverage. Existing events, exclusions and unresolved observations remain in force. Importing the same selection again reactivates it. Unread or lost scans cannot be retired.

### Reading the Costs view

In the v0.2 RC2 [dashboard](dashboard.md), the five cash-flow lines cover the entire statement. Reset usage filters to see the comparison. A single difference, a bounded range and a withheld comparison are distinct outcomes. Inspect the reported reasons before trusting a partial estimate. Where amounts exceed the browser’s exact integer range, use the downloaded report with an exact integer reader.

The [browser exercise](../examples/check-dashboard.py) imports into an empty account with a $20 subscription. A fully scanned empty month yields a −$20 difference. A Codex reading of 10 input and 10 output tokens crossing the start of March adds between 0 and 30 nanodollars at synthetic inclusive rates of 1 and 2. Only a range is available. Removing the rates withholds the comparison and leaves the statement visible.

### Comparison gaps

The [JSON contract](openapi.json) lists the values of `financial.comparison_gaps`. Multiple reasons can apply. When this list is empty, inspect `uncertain_intervals` to distinguish a point comparison from a supported range.

| Reason | What to check |
| --- | --- |
| `period_open` | Wait for the exclusive end of the billing period. |
| `scan_before_period_end` | Import each active input after the period ends. Check the host clock and any retired sources. |
| `incomplete_scan` | Finish the scan and check for lost tails or import bounds that exclude part of the period. |
| `unsettled_usage` | Resolve unfinished OpenCode steps or missing settlement evidence. |
| `missing_scanner_evidence` | Check for missing scans, hybrid deliveries or ledger migrations. Reconcile the original inputs in a fresh ledger. |
| `unresolved_baseline` | Reconcile the missing prefix of a cumulative Codex observation. |
| `missing_quantities` | Check whether every required token quantity is known. |
| `unpriced_tokens` | Check effective prices by date, provider, model and token class. |
| `disputed_evidence` | Review competing revisions or undated suppressions. |
| `undated_usage` | Resolve unknown event dates before assigning usage to a month. |
| `unbounded_exclusions` | Review invalid or ambiguous rows whose effect cannot be bounded to a period. |
| `deleted_usage` | Review suppressed usage inside the period. |
| `incomplete_statement` | Supply charges, subscriptions and credits, including explicit zeroes where known. |
| `unpriced_interval` | Check for a consistent price throughout the usage interval, even when it falls entirely inside the statement. |

## Statement budget alerts

Add `--budget-nano-usd 20000000000` to the fixed-interval [statement report](#check-a-closed-period-locally) to check a USD 20 budget. The optional `financial.over_budget` field is true only when observed net charges exceed the limit, false at or below the limit, and null for an open period or missing charges, subscriptions or credits. Payments never increase usage cost. Unpriced tokens can prevent a price comparison without invalidating the observed statement.

The [private report endpoint](history.md#private-report-endpoint) accepts the same budget flag at startup. With `--dashboard`, open **Costs** to see the decision. Reset any filters to view the entire statement period. A missing or mismatched statement supplies no budget decision.

For a local notification, filter a successful JSON report before handing it to any recipient. This example prints only the decision.

```bash
set -o pipefail
agent-usage-exporter report --account demo --since 2026-03-01 --until 2026-04-01 \
  --statement bill.toml --budget-nano-usd 20000000000 |
  jq -r 'if .financial.over_budget == null then "Unknown statement budget"
         elif .financial.over_budget then "Statement budget exceeded"
         else "Within statement budget" end'
```

For earlier warnings, see the [live estimate and usage alerts](../examples/README.md#usage-notifications).
