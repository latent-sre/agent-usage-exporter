# Local subscription forecasts

Use one private directory per isolated profile, with one account per agent. Never combine files from different accounts. Add `forecast_dir = "trend"` to a [live profile](preview.md#activity-and-quota) with quota enabled. Alternatively pass `serve --forecast-dir trend` alongside the source and quota flags. Use a dedicated empty directory. Both `doctor` and `serve` require a quota feed when forecasting is configured. They reject a forecast directory that contains, lies inside or matches a quota helper or live state directory, even before those directories exist. The exporter samples the latest accepted meters at discovery time. This can skip intermediate readings. It makes no provider requests.

For stronger isolation on a new empty directory, set `forecast_profile = "lab1"` or pass `--forecast-profile lab1` on the writer. Choose an opaque alias for this combination of accounts using 1–32 ASCII letters, digits, hyphens or underscores. The owner-only `profile.keyed` stores a keyed digest using the live state secret. A changed state key, changed alias or omitted alias then prevents writing in that directory. Keep the binding when rotating observations. Previously unbound histories still work without the option. Never supply a real account ID. Switching provider logins without changing the profile cannot be detected from normalized readings. Stop the writer and start a new directory and profile after a switch.

Run `agent-usage-exporter forecast --directory trend --pretty` to inspect a formatted report, or omit `--pretty` for compact JSON. Use the same `--quota-ttl` as the service, 300 seconds by default. For reproducible offline checks, `--as-of` selects a Unix second and ignores later observations. The output contains the **last observed** percentage and timestamp even when the current projection is withheld. A stale observation cannot establish today's balance. Each bucket and duration is separate. A correction to the expected reset before the previous deadline does not by itself establish a new window.

When a private scrape token and forecast directory are both configured, that bearer also authorizes `GET /api/v1/forecast` on the loopback scrape listener. It returns the same local estimates with the service TTL. Check the [scrape trust boundary](../SECURITY.md#trust-boundaries) before enabling recording. Requests cannot supply a time or scope. See the [live interface](interfaces.md#live-forecast-access) and the [recorder health gauge](metrics.md#forecast-recording).

The owner-only `observations.jsonl` holds the agent, bucket, window, UTC observation seconds and nanoseconds, reset seconds, and optional fractional balance. No raw status line, prompts or account IDs. Record changes and an initial snapshot on restart. For unchanged levels, retain a newer observation at most once per half TTL (150 seconds by default, capped at 15 minutes). The saved time always comes from a real observation. A forecast can therefore expire before the live gauge. Exact repeats collapse on read. Earlier whole-second records default to zero nanoseconds. An already elapsed Antigravity reset withholds only that meter and cannot score an earlier window. Sampling stops at 4 MiB or a write failure and emits a fixed diagnostic. Token collection continues. Stop the writer before archiving or removing this private history. Readers skip an unterminated tail. A restarted recorder trims an interrupted sample before appending. Inspect `incomplete_tail` and `invalid_rows`. A malformed complete line discards the affected meter’s earlier history, or all earlier history when its identity is unreadable. Start a new directory after account changes. There is no automatic retention, peer synchronization or provider refresh.

## Interpreting a projection

The baseline uses the first and last readings of the latest continuous segment within six hours in one reset period. Require three distinct observations spanning at least ten minutes. A gap over an hour, conflicting observations at one time, a rising balance or a changed reset suppresses a rate until the series is continuous again. Missing ratios or deadlines and expired observations have separate reasons. Absolute amounts alone cannot supply a percentage. A zero rate preserves the remaining percentage with no predicted exhaustion. Rates use percentage points per hour. Sustainable pace is measured at the observation, with no assumption of transferable capacity.

The [shared example](v0.2.md#shared-subscription-example) at 35% remaining with ten hours left gives 3.5 sustainable points per hour. With recent use at five points per hour the predicted deadline is seven hours away. A duplicate observation contributes no capacity. The exporter computes the same three what-if scenarios for the CLI and API from that observation, holding remaining capacity and the reset time fixed.

| Constant pace | Points per hour | Exhaustion before reset | Unused at reset |
| --- | ---: | --- | ---: |
| Half recent | 2.5 | None | 10% |
| Recent | 5 | After 7 hours | 0% |
| 1.5 times recent | 7.5 | After 4 hours 40 minutes | 0% |

`confidence: single_window` describes limited evidence. No calibrated probability is available. Each projection reports one `support_windows` together with its actual `observations` and `span_seconds`. The meter’s `independent_windows` includes incomplete or unscored windows and only describes observed history. Display values and rate comparisons use six decimal places so equal displayed rates do not trigger a warning. Deadlines and unused capacity use the unrounded rate.

A null projection carries one `withheld` reason.

| Value | Reason |
| --- | --- |
| `missing_reset` | No reset time was observed |
| `missing_ratio` | No usable fractional balance was observed |
| `stale` | Reset or TTL has elapsed |
| `sparse` | Fewer than three observations or less than ten minutes of coverage |
| `discontinuous` | Too little consistent evidence after an interruption or contradiction |
| `refresh_required` | A projected exhaustion has already passed without a confirming reading |
| `conflicting_observations` | In the post-RC1 build, simultaneous readings disagree. The balance is unknown and a reset appears only if all copies agree. |

## Comparison

The post-RC1 build groups receipts at the same nanosecond before determining reset boundaries. It discards conflicting balances independently of input order. Three later consistent readings spanning at least ten minutes can restore a projection. The conflicted window remains ineligible for historical comparisons.

In Subscriptions, **Forecast history** shows each method’s eligible windows, withheld predictions, false warnings, missed exhaustions and mean absolute timing error. For a method with no timed predictions the mean is unknown. Use the same meter, profile and observation cutoff for CLI comparisons. A withheld forecast counts against the method’s coverage even if the final outcome is known.

`backtest.excluded` counts disqualified windows separately from withheld predictions. The first applicable reason wins in the order below. The current unfinished window remains outside these counts.

| Reason | Interpretation |
| --- | --- |
| `conflicting_observations` | Receipts disagree at a single instant. |
| `inconsistent_reset` | The reset changed, was missing within the window or had elapsed by the last observation. |
| `missing_ratio` | A fractional reading was absent. |
| `balance_increased` | A refill, adjustment or profile switch could invalidate the outcome. A zero followed by a positive balance before the same reset cannot confirm exhaustion. |
| `outcome_unknown` | No observed zero and no final reading close enough to reset. |

Only windows with an identifiable end can be evaluated. When simultaneous final receipts give different deadlines, the reported reset stays unknown. The latest of those deadlines bounds the excluded period so a later clean window can still be scored. If a deadline is missing, the period can remain open. Neither excluded windows nor unscored predictions establish prediction accuracy. The [browser check](../examples/check-dashboard.py) uses a 60-second error on one confirmed exhaustion, one excluded refill and one ongoing period.

The [synthetic trial](../tests/forecast.rs) scores one prediction at the third observation per independent reset, using only the prefix available then. Score a completed period only with observed exhaustion or a final observation within five minutes of reset and compatible ratio and reset evidence. Exact repeats collapse. Contradictory readings at one instant exclude the whole affected window from both scoring and later weekday estimates, regardless of input order. Timing uses the first observed zero, so it includes sampling delay. The alternative averages earlier eligible third-observation rates for the same UTC weekday and requires two previous periods. A backtest's `support_windows` describes its last issued prediction and is zero before the first prediction.

In a separate mixed-weekday trial, rates of 5 and 7 on the same UTC weekday give a reference of 6. A 30-point reading on another day contributes nothing. The current 9-point pace exceeds both earlier same-day rates. With 20 points left and two hours to reset, averaging all three previous days would predict 28 points of use and raise a false warning. The same-day estimate predicts 12 points of use and correctly avoids it. The `same_weekday_utc` block reports the support count and sets `above_historical_range` only when at least two eligible windows exist. This compares the current pace against earlier third-observation rates. It can flag an unusual pace, but differences in sampling or workload can explain it. With less support, the reference and flag stay null. `above_sustainable_rate` compares the pace only to the present balance and reset.

| Four artificial completed windows | Timed estimates | Mean absolute timing error | False warnings | Missed exhaustions | Withheld |
| --- | ---: | ---: | ---: | ---: | ---: |
| First three readings | 3 | 60 seconds | 1 | 0 | 0 |
| Same weekday | 1 | 60 seconds | 1 | 0 | 2 |

These are early-window predictions. They do not measure the later rolling six-hour projection. Each observed zero arrived one minute later than projected. In the fourth period consumption stopped. Keep the recent baseline until independent real windows show lower error or fewer warnings at comparable coverage. These examples test arithmetic and abstention, with no evidence of predictive accuracy for real accounts.
