# Embedded dashboard

Start from a synthetic [demo](../examples/README.md#try-the-synthetic-month) with the development binary on PATH. Each listener serves its own view at `/` when explicitly enabled. All assets ship in the executable. Grafana provisioning remains independent. Use a trusted single-user host and loopback only.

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

CSV rejects workload detail. The optional `--workloads` switch on the API or JSON report includes counts of corrected events, workload hints and per-report project and session numbers. Project grouping requires a configured import alias. Only Codex intervals currently retain a session reference. Numbers can change on refresh. Raw IDs and project names stay private. Above 256 groups the entire detail table is withheld. Narrow the interval to retry. Version and context comparisons require evidence absent from these historical facts.

For live activity, run the following from the same demo directory in another terminal.

```sh
agent-usage-exporter serve --dashboard --scrape-token-file scrape.token \
  --claude claude.jsonl --codex codex.jsonl --codex-quota
```

Open `http://127.0.0.1:9108/` with the **scrape** token. A configured service can set `dashboard = true` alongside `scrape_token_file`. This view reads the authenticated scrape every five seconds while visible. Check reader health, observation time and recovery independently of live usage. Use the live dashboard only if sharing the scrape credential with this browser is acceptable. Otherwise keep this listener headless. A 401 locks the page. A busy or unavailable listener leaves the last view visible with a stale warning. Forecasts and statement totals require builds and profiles with those optional features. A missing forecast route is checked once per page load. It makes no provider requests. If the authenticated forecast endpoint is available, the subscriptions view compares the recent rate with half and 1.5 times that pace, holding the observed reset fixed. Withheld projections show their reason. On a report listener configured with a statement, Costs separates cash-flow totals for the whole scope from filtered estimates. Counters reset at startup. Never add the history and activity totals together. Remove the optional settings and restart to disable the UI.

## Browser regression

With Python Playwright and Chromium installed in a disposable environment, run `python3 examples/check-dashboard.py target/debug/agent-usage-exporter` after a debug build. Append `--firefox` for the Firefox run. The [test](../examples/check-dashboard.py) verifies a CLI and downloaded JSON match, keyboard drill-down, light and dark views at 360 and 1,280 pixels, locking, no external page requests and a fresh +80 in live mode. The [operator test](../tests/operator.rs) independently checks unauthorized reads, overrides, mutating methods and the original ledger bytes.
