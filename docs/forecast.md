# Local subscription forecasts

Use one private directory per isolated profile, with one account per agent. Never combine files from different accounts. Add `forecast_dir = "trend"` to a [live profile](preview.md#activity-and-quota) with quota enabled. Alternatively pass `serve --forecast-dir trend` alongside the source and quota flags. Use a dedicated empty directory outside other provider and state directories. The exporter samples the latest accepted meters at discovery time. This can skip intermediate readings. It makes no provider requests.

Run `agent-usage-exporter forecast --directory trend`. Use the same `--quota-ttl` as the service, 300 seconds by default. For reproducible offline checks, `--as-of` selects a Unix second and ignores later observations. The output contains the **last observed** percentage and timestamp even when the current projection is withheld. A stale observation cannot establish today's balance. Each bucket and duration is separate. A correction to the expected reset before the previous deadline does not by itself establish a new window.

When a private scrape token and forecast directory are both configured, that bearer also authorizes `GET /api/v1/forecast` on the loopback scrape listener. It returns the same local estimates with the service TTL. Omit the directory if the scrape audience should not see forecasts. Requests cannot supply a time or scope. No new Prometheus series or remote delivery is enabled.

The owner-only `observations.jsonl` holds the agent, bucket, window, UTC observation seconds and nanoseconds, reset seconds, and optional fractional balance. No raw status line, prompts or account IDs. Changes only, plus an initial snapshot on restart. Exact repeats collapse on read. Earlier whole-second records default to zero nanoseconds. An already elapsed Antigravity reset withholds only that meter and cannot score an earlier window. Sampling stops at 4 MiB or a write failure and emits a fixed diagnostic. Token collection continues. Stop the writer before archiving or removing this private history. Inspect incomplete writes before reuse. Start a new directory after account changes. There is no automatic retention, peer synchronization or provider refresh.

## Interpreting a projection

The baseline uses the first and last compatible observations from the last six hours in one reset period. Require three distinct observations spanning at least ten minutes. A gap over an hour, conflicting observations at one time, a rising balance or a changed reset suppresses a rate until the series is continuous again. Missing ratios or deadlines and expired observations have separate reasons. Absolute amounts alone cannot supply a percentage. A zero rate preserves the remaining percentage with no predicted exhaustion. Rates use percentage points per hour. Sustainable pace is measured at the observation, with no assumption of transferable capacity.

The [shared example](v0.2.md#shared-subscription-example) at 35% remaining with ten hours left gives 3.5 sustainable points per hour. With recent use at five points per hour the predicted deadline is seven hours away. A duplicate observation contributes no capacity. The estimate has single-window support regardless of the number of observations. The total independent-window count describes the available history.

## Comparison

The [synthetic trial](../tests/forecast.rs) scores one prediction at the third observation per independent reset, using only the prefix available then. Score a completed period only with observed exhaustion or a final observation within five minutes of reset and compatible ratio and reset evidence. Timing uses the first observed zero, so it includes sampling delay. The alternative averages earlier eligible third-observation rates for the same UTC weekday and requires two previous periods.

| Four artificial completed windows | Timed estimates | Mean absolute timing error | False warnings | Missed exhaustions | Withheld |
| --- | ---: | ---: | ---: | ---: | ---: |
| Recent rate | 3 | 60 seconds | 1 | 0 | 0 |
| Same weekday | 1 | 60 seconds | 1 | 0 | 2 |

Each observed zero arrived one minute later than projected. In the fourth period consumption stopped. Keep the recent baseline until independent real windows show lower error or fewer warnings at comparable coverage. These examples test arithmetic and abstention, with no evidence of predictive accuracy for real accounts.
