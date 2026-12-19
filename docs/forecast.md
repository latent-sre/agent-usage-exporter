# Local subscription forecasts

Use one private directory per isolated profile, with one account per agent. Never combine files from different accounts. Add `forecast_dir = "trend"` to a [live profile](preview.md#activity-and-quota) with quota enabled. Alternatively pass `serve --forecast-dir trend` alongside the source and quota flags. Use a dedicated empty directory. Both `doctor` and `serve` require a quota feed when forecasting is configured. They reject a forecast directory that contains, lies inside or matches a quota helper or live state directory, even before those directories exist. The exporter samples the latest accepted meters at discovery time. This can skip intermediate readings. It makes no provider requests.

For stronger isolation on a new empty directory, set `forecast_profile = "lab1"` or pass `--forecast-profile lab1` on the writer. Choose an opaque alias for this combination of accounts using 1–32 ASCII letters, digits, hyphens or underscores. The owner-only `profile.keyed` stores a keyed digest using the live state secret. A changed state key, changed alias or omitted alias then prevents writing in that directory. Keep the binding when rotating observations. Previously unbound histories still work without the option. Never supply a real account ID. Run `doctor --config exporter.toml` before restarting. The current source checks an existing binding with the selected state key and prints `forecast compatible=true` on success. It never creates the directory or a new key. RC2 checks this binding only on writer startup. Neither check proves that the provider login stayed the same. Stop the writer and start a new directory and profile after a switch.

Run `agent-usage-exporter forecast --directory trend --pretty` to inspect a formatted report, or omit `--pretty` for compact JSON. Use the same `--quota-ttl` as the service, 300 seconds by default. For reproducible offline checks, `--as-of` selects a Unix second and ignores later observations. In the current source, a damaged reading with a valid later timestamp also stays outside that replay. Damage without a readable timestamp still interrupts history. The output contains the **last observed** percentage and timestamp even when the current projection is withheld. A stale observation cannot establish today's balance. Each bucket and duration is separate. A correction to the expected reset before the previous deadline does not by itself establish a new window.

When a private scrape token and forecast directory are both configured, that bearer also authorizes `GET /api/v1/forecast` on the loopback scrape listener. It returns the same local estimates with the service TTL. Check the [scrape trust boundary](../SECURITY.md#trust-boundaries) before enabling recording. Requests cannot supply a time or scope. See the [live interface](interfaces.md#live-forecast-access) and the [recorder health gauge](metrics.md#forecast-recording).

The owner-only `observations.jsonl` holds the agent, bucket, window, UTC observation seconds and nanoseconds, reset seconds, and optional fractional balance. No raw status line, prompts or account IDs. Record changes and an initial snapshot on restart. For unchanged levels, retain a newer observation at most once per half TTL (150 seconds by default, capped at 15 minutes). The saved time always comes from a real observation. A forecast can therefore expire before the live gauge. Exact repeats collapse on read. Earlier whole-second records default to zero nanoseconds. An already elapsed Antigravity reset withholds only that meter and cannot score an earlier window. Sampling stops at 4 MiB or a write failure and emits a fixed diagnostic. Token collection continues. Stop the writer before archiving or removing this private history. Readers skip an unterminated tail. A restarted recorder trims an interrupted sample before appending. Inspect `incomplete_tail` and `invalid_rows`. Each line must be a JSON object. Arrays cannot supply a timestamp, meter identity or reading. A malformed complete line discards only the affected meter’s earlier history when the agent, bucket and duration uniquely identify a supported meter. Missing, repeated or unsupported identity fields interrupt all earlier histories. Later clean readings can establish a new projection. Start a new directory after account changes. There is no automatic retention, peer synchronization or provider refresh.

## Interpreting a projection

The baseline uses the first and last readings of the latest continuous segment within six hours in one reset period. Require three distinct observations spanning at least ten minutes. A gap over an hour, conflicting observations at one time, a rising balance or a changed reset suppresses a rate until the series is continuous again. Missing ratios or deadlines and expired observations have separate reasons. Absolute amounts alone cannot supply a percentage. A zero rate preserves the remaining percentage with no predicted exhaustion. Rates use percentage points per hour. Sustainable pace is measured at the observation, with no assumption of transferable capacity.

The [shared example](v0.2.md#shared-subscription-example) at 35% remaining with ten hours left gives 3.5 sustainable points per hour. With recent use at five points per hour the predicted deadline is seven hours away. A duplicate observation contributes no capacity. The exporter computes the same three what-if scenarios for the CLI and API from that observation, holding remaining capacity and the reset time fixed.

| Constant pace | Points per hour | Exhaustion before reset | Unused at reset |
| --- | ---: | --- | ---: |
| Half recent | 2.5 | None | 10% |
| Recent | 5 | After 7 hours | 0% |
| 1.5 times recent | 7.5 | After 4 hours 40 minutes | 0% |

`confidence: single_window` describes limited evidence. The rolling projection has no calibrated probability. Historical calibration applies only to the early decision at the third observation. Each projection reports one `support_windows` together with its actual `observations` and `span_seconds`. The meter’s `independent_windows` includes incomplete or unscored windows and only describes observed history. Display values and rate comparisons use six decimal places so equal displayed rates do not trigger a warning. Deadlines and unused capacity use the unrounded rate.

A null projection carries one `withheld` reason.

| Value | Reason |
| --- | --- |
| `missing_reset` | No reset time was observed |
| `missing_ratio` | No usable fractional balance was observed |
| `stale` | Reset or TTL has elapsed |
| `sparse` | Fewer than three observations or less than ten minutes of coverage |
| `discontinuous` | Too little consistent evidence after an interruption or contradiction |
| `refresh_required` | A projected exhaustion has already passed without a confirming reading |
| `conflicting_observations` | Simultaneous readings disagree (v0.2 RC2). The balance is unknown and a reset appears only if all copies agree. |

## Comparison

v0.2 RC2 groups receipts at the same nanosecond before determining reset boundaries. It discards conflicting balances independently of input order. Three later consistent readings spanning at least ten minutes can restore a projection. The conflicted window remains ineligible for historical comparisons.

In Subscriptions, **Forecast history** shows each method’s eligible windows, support windows, withheld predictions, false warnings, missed exhaustions and mean absolute timing error. Support describes the last issued prediction and stays visible when the current projection is withheld. It is zero before a method first makes a prediction. For a method with no timed predictions the mean is unknown. Use the same meter, profile and observation cutoff for CLI comparisons. A withheld forecast counts against the method’s coverage even if the final outcome is known.

`backtest.excluded` counts disqualified windows separately from withheld predictions. The first applicable reason wins in the order below. The current unfinished window remains outside these counts.

| Reason | Interpretation |
| --- | --- |
| `conflicting_observations` | Receipts disagree at a single instant. |
| `inconsistent_reset` | The reset changed, was missing within the window or had elapsed by the last observation. |
| `missing_ratio` | A fractional reading was absent. |
| `balance_increased` | A refill, adjustment or profile switch could invalidate the outcome. A zero followed by a positive balance before the same reset cannot confirm exhaustion. |
| `outcome_unknown` | No observed zero and insufficient follow-up to assess the outcome. |

Only windows with an identifiable end can be evaluated. When simultaneous final receipts give different deadlines, the reported reset stays unknown. The latest of those deadlines bounds the excluded period so a later clean window can still be scored. If a deadline is missing, the period can remain open. Neither excluded windows nor unscored predictions establish prediction accuracy. The [browser check](../examples/check-dashboard.py) includes three timed exhaustions, one excluded refill and one ongoing period. It checks the last prediction’s support while the current forecast is stale and again after a fresh reading.

The [synthetic trial](../tests/forecast.rs) scores one prediction at the third observation per independent reset, using only the prefix available then. Score a completed period only with observed exhaustion or a final reading within five minutes of reset and compatible ratio and reset evidence. Timing uses the first observed zero, so it includes sampling delay. The alternative averages earlier eligible third-observation rates for the same UTC weekday and requires two previous periods.

The current source [checks predictions against later observations](https://otexts.com/fpp3/toolbox.html#time-series-cross-validation). To score a prediction of exhaustion as a false warning, the final positive balance must be observed after the third reading and at or after every predicted exhaustion for that period. Otherwise the period is excluded from both scores and weekday support. For example, RC2 counted a warning issued at second 600 for second 621 as false when the only remaining evidence was the reset at 900. With this change, a final positive reading at 610 is still inconclusive. A positive reading at 800 satisfies the false-warning rule.

In a separate mixed-weekday trial, rates of 5 and 7 on the same UTC weekday give a reference of 6. A 30-point reading on another day contributes nothing. The current 9-point pace exceeds both earlier same-day rates. With 20 points left and two hours to reset, averaging all three previous days would predict 28 points of use and raise a false warning. The same-day estimate predicts 12 points of use and correctly avoids it. The `same_weekday_utc` block reports the support count and sets `above_historical_range` only when at least two eligible windows exist. This compares the current pace against earlier third-observation rates. It can flag an unusual pace, but differences in sampling or workload can explain it. With less support, the reference and flag stay null. `above_sustainable_rate` compares the pace only to the present balance and reset.

| Four artificial completed windows | Timed estimates | Mean absolute timing error | False warnings | Missed exhaustions | Withheld |
| --- | ---: | ---: | ---: | ---: | ---: |
| First three readings | 3 | 60 seconds | 1 | 0 | 0 |
| Same weekday | 1 | 60 seconds | 1 | 0 | 2 |

These are early-window predictions. They do not measure the later rolling six-hour projection. Each observed zero arrived one minute later than projected. In the fourth period consumption stopped. Keep the recent baseline until independent real windows show lower error or fewer warnings at comparable coverage. These examples test arithmetic and abstention, with no evidence of predictive accuracy for real accounts.

## Check a private recording

Use one stable profile. Keep the original file protected and pick an observation cutoff before examining the outcomes. Repeat at a second cutoff once independent resets have elapsed. In Bash with Python 3 and a checkout of this revision, set `trend` to the recording directory and `cutoff` to an integer Unix second.

```sh
set -o pipefail
agent-usage-exporter forecast --directory "$trend" --as-of "$cutoff" |
  python3 examples/check-reports.py
```

The [offline check](../examples/check-reports.py) reads one JSON report on standard input and prints counts and timing errors by meter number in that report. It never opens a recording or contacts a provider. Use the original JSON privately to identify the same agent, bucket and window at both cutoffs. Meter numbers can change if a new bucket appears.

Exit 0 means both methods issued at least one prediction per meter and the counts reconcile. Exit 2 means incomplete evidence, including an interrupted append. Exit 1 means invalid or inconsistent input. On the four-window example above expect four recent predictions and two weekday predictions, with one false warning each. The mean error is 60 seconds for both, based on three and one timed predictions respectively. Compare errors only alongside coverage. Do not turn this small sample into a confidence percentage. A future accuracy claim needs observed outcomes from real independent windows on the same profile.

## Calibrate early warnings

Use the source build with the [private recording check](#check-a-private-recording) or open **Subscriptions**. Each meter's `backtest.calibration` separates the recent and same-weekday methods. A warning predicts exhaustion before reset. A no-warning decision can still be followed by exhaustion. The dashboard shows both outcomes, including misses. Eligible periods use the same third-observation decision and held-out outcome rules as the timing comparison. Changing accounts requires a new recording.

Each decision class reports its completed windows, observed exhaustions, fraction exhausted and a [95% Wilson interval](https://www.itl.nist.gov/div898/handbook/prc/section2/prc241.htm). For example, one exhaustion in two warnings gives 50% with a broad interval of about 9%–91%. The interval assumes independent comparable windows. Correlated workloads, dropped samples and unknown outcomes can bias the result. With no support, both rate and interval are null.

`next_probability` estimates exhaustion for the next early decision **of that class** using (exhaustions + 1) / (windows + 2). Adding one prior outcome of each kind avoids immediate certainty. For each later window, score this estimate before learning the outcome. The first example of each class has no prior estimate and cannot be scored. `tested` counts the remaining predictions. `brier` gives mean squared error against 0 or 1. Compare it with `binary_brier` for the original yes/no predictions over exactly the same cases. Lower is better. Both are null without tests. Different methods can cover different periods. Keep the rolling projection's single-window confidence separate.

Run `cargo test --locked --test forecast calibration_scores`. A four-window synthetic trial repeated every prefix sample. Each class saw one exhaustion and one non-exhaustion. Two later predictions scored 0.444444 against 1.0 for binary decisions. Chromium and Firefox displayed the correct support counts and probabilities in the [dashboard trial](dashboard.md#browser-regression). These trials establish arithmetic and display behavior. Real calibration requires completed resets from an approved stable profile.
