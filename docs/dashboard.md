# Embedded dashboard

Start from a synthetic [demo](../examples/README.md#try-the-synthetic-month) with the [verified v0.2 binary](release.md#run-the-verified-files) on PATH. Each listener serves its own view at `/` when explicitly enabled. All assets ship in the executable. Grafana provisioning remains independent. Use a trusted single-user host and loopback only.

```sh
umask 077
agent-usage-exporter demo --directory lab
cd lab
openssl rand -hex 32 > report.token
openssl rand -hex 32 > scrape.token
agent-usage-exporter api --dashboard --workloads --token-file report.token \
  --account demo --key-file demo.key --prices prices.toml \
  --since "$(date -u -d '30 days ago' +%F)" --until "$(date -u -d tomorrow +%F)"
```

Open `http://127.0.0.1:9109/` and paste the report token into the password field. Keep it out of URLs, command arguments and browser storage. The one-time-code hint discourages autofill. Decline password saving and use a trusted browser profile. The static shell has no data. The page uses the [scoped daily API](history.md#private-report-endpoint) with a bearer held in memory. Lock clears the page. The full JSON download includes the whole authorized interval regardless of active filters. Protect downloaded copies separately.

The demo should show 33,511 tokens across 32 events. Select a day with the keyboard or filter by agent and model. The date controls include the final displayed day. The API still excludes the upper bound. Use the same calendar zone for CLI comparisons. To check a DST transition, restart with `--zone America/Chicago --since 2026-03-08 --until 2026-03-09` and the [spring transition fixture](history.md#local-replay). A day with no credited usage does not establish that collection worked.

On the Workloads tab, filter by workload or the report-local project number. Project filtering resets on refresh because project numbers are scoped to one response. The [JSON contract](history.md#private-report-endpoint) explains the grouping limit, correction counts and sync age. System shows these counts and the scanner exclusions even with detail disabled. Version and context comparisons require evidence absent from these historical facts.

For live activity, run the following from the same demo directory in another terminal.

```sh
agent-usage-exporter serve --dashboard --scrape-token-file scrape.token \
  --claude claude.jsonl --codex codex.jsonl --codex-quota
```

Open `http://127.0.0.1:9108/` with the **scrape** token. A configured service can set `dashboard = true` alongside `scrape_token_file`. The page reads [live activity](interfaces.md#read-only-http-api) every five seconds while visible. Download fresh scrape fetches the full authenticated `/metrics` text at click time. Use the live dashboard only if sharing the scrape credential with this browser is acceptable. A 401 locks the page. A busy or unavailable listener leaves the last view visible with a stale warning.

On a fresh demo, Subscriptions should show the Codex weekly meter at 35% remaining with a last observation and reset time. The reading comes from the local Codex fixture. After expiry, its last observation stays visible and the balance becomes unavailable. No provider requests are made. A historical SQLite report alone has no quota feed. The proposed shared, multi-machine quota example remains [open](v0.2.md#shared-subscription-example).

### Optional integrations

With [local recording](forecast.md) enabled, Subscriptions shows observations and conditional projections. Only the post-RC1 build adds [historical prediction scores and exclusions](forecast.md#comparison). The browser checks for a missing forecast route once per page load.

With a [matching operator statement](financial.md#statement), Costs keeps full-period cash flows separate from usage filters. The full estimate follows the server total, including a verified $0.00 for a covered empty period. A filter without pricing evidence shows Unknown. See the [post-RC1 comparison display](financial.md#reading-the-costs-view) for supported ranges and coverage gaps.

Counters reset at startup. Never add the history and activity totals together. Remove the optional settings and restart to disable the UI.

## Checking collection coverage

These additions are available in the post-RC1 development build. Activity shows classified usage and recorded routes separately. Compare the route and classified totals with the [OpenCode and Codex check](../examples/README.md#opencode-and-codex) using `--check-activity`. Never add the provider rows a second time. A service name cannot identify the paid account.

| Input and evidence | What to check |
| --- | --- |
| [OpenCode 2.5.1 synthetic SQLite and Go](metrics.md#opencode-go) | Compare the recorded model route with Grafana panel 33. Inspect the quota feed separately. A Go balance alone cannot resolve fallback billing. |
| [Codex 0.177.3 fixture and 0.177.4 installed checks](metrics.md#input-coverage) | Check explicit provider metadata, observed versions, session starts and completed turns separately. An observed build cannot identify the version behind each token. |
| [Claude Code and Antigravity CLI checks](qualification.md#installed-cli-checks) | Inspect source and quota health independently. Missing provider points leave classified tokens visible. |

The headline separates file readers, native OTLP writers and quota feeds. It shows Unknown until the first check, then counts only reported results. Open System for per-agent readings, cumulative gaps and forecast recorder health. See the [reader quality rules](interfaces.md#read-only-http-api) and [recording limit](forecast.md).

In Usage, reset all filters to see the authorized provider totals. The daily rows cannot allocate routes to a selection. In Models, enable `--workloads` for a second table with event counts and mean tokens per event by workload, agent and model. If detail is disabled or truncated, Models keeps the aggregate table and explains how to obtain the comparison. An event can represent multiple requests. Unknown workloads and mixed versions limit comparisons. The exporter has no current context snapshot or verified session end in these counters. It leaves occupancy and duration unavailable.

## Browser regression

With Python Playwright and Chromium installed in a disposable environment, run `python3 examples/check-dashboard.py target/debug/agent-usage-exporter` after a debug build. Append `--firefox` for the Firefox run. The [test](../examples/check-dashboard.py) checks the demo total and costs against the fixture quantities and separately compares the download with CLI JSON. It covers light and dark views at 360 and 1,280 pixels, keyboard drill-down, workload and project filters, lock and retry behavior, a fresh +80, the 35% meter, an empty ledger and unavailable fields. The Chicago spring transition case includes exactly two events totaling 30 tokens over a 23-hour day. Post-RC1 checks exercise forecast support with and without a current estimate, refill exclusions, full-period differences, interval ranges and missing prices. The [operator test](../tests/operator.rs) independently checks unauthorized reads, overrides, mutating methods and the original ledger bytes.
