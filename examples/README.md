# Verify the operator view

Run on a disposable single-user Linux machine. Build the exporter with `cargo build --locked --release`. Put `alloy`, `prometheus`, `otelcol` and `grafana` on PATH. Use Python 3.10 or newer. Pass Grafana's installation directory containing `conf/defaults.ini` and `public`.

```sh
python3 examples/verify.py --grafana-home /usr/share/grafana --hold
```

The script runs all five processes on ephemeral loopback ports with temporary storage and synthetic files. Grafana permits anonymous viewing inside this test. Use an isolated host or network namespace. The script prints the URL after numerical checks. Open the [dashboard](dashboard.json), then press Enter to stop and clean up. Omit `--hold` for automated verification. To reuse the dashboard, provision a Prometheus datasource with UID `agent-prom` or replace the UID. Scope queries to one job and instance in a shared backend.

The script warms up Codex with one output token, then appends the same synthetic observations twice. It compares exact values at the scrape, the backend receiving Alloy writes, Grafana's provisioned queries and separate Collector HTTP and gRPC exports.

| Provider | Expected live increment | Dashboard after the test |
| --- | --- | --- |
| Claude | 400 uncached input, 600 reads, 25 writes, 80 output | 1,105 classified across four series |
| Codex | 400 uncached input, 600 reads, 50 output, 30 reasoning, followed by 37 total-only tokens | 51 output including warm-up, 1,118 reported including warm-up, 37 unclassified |
| agy | 100 input, 400 cache reads, 31 inclusive output | 531 on `gemini-4-neon-high` |

Add `--forecast --alloy` to the automated test to check the **Forecast recorder** panel. The harness fills the disposable 4 MiB file, updates Claude’s five-hour meter and verifies recorder health falls from 1 to 0 while the remaining quota changes from 76.5% to 45% on all five outputs.

The three diagnostic panels separate accounting exclusions, quota rejections and suppressed duplicates. The test sends one regressing Codex total and one unsupported quota pool. It expects one exclusion, one rejected quota observation and one aggregate discrepancy. A subsequent valid increment still uses the original baseline. See the [reason catalog](../docs/metrics.md#reader-health-and-accounting-quality).

The [counting rules](../docs/metrics.md#token-consumption) explain why the Codex reported total already includes the 37. The chart uses a five-minute rate estimate. Stat panels show the exact values. Times printed are cumulative elapsed times for sequential checks and include polling delays.

Add `--native` to send four synthetic Claude cumulative streams from a second OpenTelemetry Collector to both input transports. The sender uses a disposable private token and uncompressed protobuf. The exporter keeps observing the matching Claude file for diagnostics. Only native observations contribute to live Claude usage. The script waits for two deliveries per point, then checks the same deltas at every output. Neither mode reads personal sessions or changes any CLI configuration.

The exporter runs from a private TOML file. The direct check and Alloy use a temporary scrape credential. The test also checks a new Codex session and a repeated completion, plus 35% remaining on a weekly primary and 75% on a five-hour secondary quota. Run with `--native --alloy` to relay both OTLP input transports and both output transports through Alloy. The output collectors still write independent files. Keep test traffic separate from production collectors.

The same replay pipes synthetic JSON through the [Claude Code quota helper](../docs/preview.md#claude-code-quota). Expect 76.5% remaining over five hours and 25% over seven days next to the two Codex windows. The raw scrape, Prometheus, Grafana and decoded OTLP outputs must agree on remaining ratios, availability, durations and reset timestamps.

Run with `--native codex` or `--native codex --alloy` for the [post-RC3 histogram fixture](../docs/qualification.md#native-cumulative-input-after-rc3-preparation). Use the matching source build. The output histogram starts with two empty buckets and an explicit zero sum. The first observation adds 80 tokens above the 60-token boundary. Both transports send it, and the panel must show 80 once. The other five histograms carry only counts and sums and advance from one to three observations, including 1,000 inclusive input tokens. The reported total rises independently by 1,080. The native subtotal panel should show 600 cache reads, zero cache writes and 30 reasoning tokens. This variant skips the warm-up token and the total-only interval. Two watched Codex files supply passive diagnostics. After the first reports 35% weekly capacity remaining, the second receives a five-second-older reading of 40%. The test waits for the delayed record at each destination, then requires 35% remaining, healthy quota collection and only the original unsupported-pool rejection. The first file still supplies the session and turn counts.

The [Antigravity status line fixture](../docs/preview.md#antigravity-cli-quota) adds an exhausted Gemini five-hour bucket, 93.78% weekly remaining, a disabled third-party five-hour bucket and 12.5 weekly units. Check the **Local quota remaining**, **Absolute quota remaining**, **Quota available** and **Quota bucket status** panels. The disabled bucket stays out of the stale quota alert. The harness compares all three providers in one snapshot, including the reset, duration and exhaustion gauges.

### Sparse Codex counters

Run the file test with `--codex-gaps --alloy` using the matching source build. After a total-only reading, the test offers input that would displace previously measured output. Expect one `invalid_total` exclusion, followed by a valid increase of 33. Import the same session twice while collection continues. The next duplicated append adds 80 inclusive output once. The scrape, Prometheus, Grafana and both Collector pipelines should agree with the ledger on 1,231 reported tokens, including the warm-up token and 70 unclassified tokens.

The test then rotates to a session with [separate input and output readings](../docs/metrics.md#implemented-coverage-with-synthetic-fixtures). It waits for a second `invalid_total` exclusion before appending live output. The next two readings add 30 output tokens. Only the last ten have adjacent totals. Expect 1,261 accounted tokens, 1,241 reported tokens and zero new rows on replay. A [fresh comparison](../docs/history.md#compare-a-fresh-import) sees only 30 tokens in the replacement file. It flags the missing 1,231 and leaves the ledger and live counters unchanged.

To compare the [historical checks](../docs/qualification.md#sparse-codex-accounting) offline, run `python3 examples/codex-load.py BEFORE_BINARY AFTER_BINARY`. Use two release builds with the same Rust toolchain. The script creates a fresh SQLite directory per measurement, alternates build order and checks the imported total and idle replay before reporting timings. The mixed case changes which counter advances. A comparison across different primary counters can require scanning earlier reservations.

Add `--incremental` on Linux with `strace` installed to test a single append after 1,024, 4,096 and 16,384 increments. The default trial times six fresh import processes and counts process-wide `pread64` calls on a seventh append. It compares total and output, steady input and output, one flat output at step two and repeated switches between primary counters. The single plateau catches up at step three. All cases must verify the expected cumulative usage without a conflict. Use `--rounds 8` to reproduce the [mixed append trial](../docs/qualification.md#ordered-append-and-settlement-checks).

Use `--multi-source 4096 --rounds 8` on Linux with `strace` to alternate between two independent sessions sharing one SQLite history. Pass `--multi-source 16384` for the larger fixture. The two builds start with copies of the same ledger created by the first binary. The script prints the median alternating append time and separate `pread64` observations for the same session, a session switch and a Codex append after an unrelated 80-token Claude import. Each run verifies totals, conflicts and idle replay. Compare the [measurements](../docs/qualification.md#alternating-sqlite-sessions) on the same machine. The automated Rust tests check evidence reuse without depending on host timing.

### SQLite read regression check

Run `python3 examples/codex-load.py --check-reads target/release/agent-usage-exporter` on Linux with `strace` installed and Python assertions enabled. The full amd64 workflow uses the static executable. The check starts two sessions with 4,096 increments each, then tests one append to the same session, one after switching sessions and one after an unrelated Claude credit. It repeats those checks with total and output, steady input and output, and a single early change of primary counter.

Each of the nine appends must make 1–256 process-wide `pread64` calls. The [qualification trial](../docs/qualification.md#sqlite-read-budget) explains the limit. A failure identifies the input pattern, the transition and the observed count. Compare both builds with `--multi-source` before changing the limit. Timings are informational. Each run also checks the expected tokens, zero conflicts and an idle replay.

### Health and freshness

Compare source availability, token collection health, the last successful scan and the age of dated usage. A working reader can be quiet or lack any timestamped events. A source can also be readable while the token format fails validation. Check scrape health separately if the entire exporter disappears.

In automated mode the stack check temporarily removes the synthetic agy input and verifies availability and token health falling to zero and recovering to one. It checks the successful scan ages and confirms that undated agy activity produces no event-age series. The [system service exercise](systemd/README.md) extends the outage and measures resource use without restarting a host.

### Offline failure exercise

On Linux with Bubblewrap, Python 3 and unprivileged network namespaces available, run `python3 examples/offline.py` after a release build. The harness exposes the binary, test script and system tools with no home directory, credentials or outside network. It fills a separate 1 MiB tmpfs, checks failure before credit, frees space and expects one +80. After killing the process it checks the scrape, diagnostics and remaining database files for the synthetic marker.

Add `--headless` to replace the interactive agy fixture with a repeated final JSON result. Expect 1,000 input, 600 cache reads, 21 output and 10 reasoning. That gives 1,631 classified and a separate reported total of 1,031 with no unclassified remainder.

### Shared history

For storage coverage, add `--shared-history` to the [OpenCode test](#opencode-and-codex). Put PostgreSQL's `initdb` and `pg_ctl` on PATH. Run as an unprivileged user. The test creates a temporary Unix-socket cluster with no TCP listener. It imports the same two OpenCode messages and Codex increment twice into direct and hybrid accounts, syncs twice, then repeats locally in SQLite. Each ledger should hold 2,240 tokens. The following increment checks that all five live outputs rise by exactly 1,080.

### OpenCode and Codex

The OpenCode check feeds the [Go helper](../docs/preview.md#opencode-go-quota) one synthetic response and verifies 70% rolling, 0% weekly and 50% monthly remaining, three distinct reset timestamps, the supplied observation time, only two fixed durations, independent weekly expiry and recovery to 100% across all five destinations. No provider login or network access is required.

Run `python3 examples/verify.py --grafana-home /usr/share/grafana --opencode --alloy` with the [v0.2 binary](../docs/release.md#run-the-verified-files). The script creates a synthetic SQLite database in WAL mode and appends Codex JSONL. It requires no OpenCode installation or provider credentials.

With a source build that checks restarted OpenCode steps, add `--stale-step`. The first scrape, panel query and decoded Collector points must show only the 1,080 OpenRouter tokens and 80 Codex tokens. The OpenAI completion predates creation by one millisecond. The test repairs it in place and checks all five destinations again.

The original panel must show 2,160 OpenCode tokens and 80 Codex tokens for the same model. The provider panel splits the 2,160 evenly between OpenAI and OpenRouter and adds 80 to OpenAI using explicit Codex session metadata. Expect 1,160 and 1,080. A pre-fork copy contributes zero. The script checks both panels against the raw scrape, Prometheus and decoded OTLP HTTP and gRPC results. Never add the two panels together. The harness also imports both inputs twice during live collection. Expect 2,240 historical tokens after replay. A fresh OpenRouter completion then raises both the live and historical totals to 3,320, including Codex.

Point `--binary` at the verified v0.2 executable. Add `--recovery` to check restarts. With RC2, add `--check-activity` to also check the authenticated dashboard’s provider breakdown, quota health and Codex session and version fields. Omit `--check-activity` with RC1, which lacks those fields. This opt-in check requires `--opencode` and cannot be combined with `--upgrade-from`.

For a source build with Codex thread-spawn support after RC2, add `--codex-spawn` to the OpenCode exercise. A copied parent header and its 620-token snapshot must contribute zero. The child's complete first response supplies the 80 Codex tokens on OpenAI. The two OpenCode steps still supply 2,160. Use `--check-activity --recovery` to verify the authenticated route, turns, restart and recovery with this variant. Keep the default fixture for earlier binaries.

### Restart recovery

For the OpenCode exercise, add `--recovery` to keep the WAL writer open across two restarts. The first has no intervening write and must show zero recovered and zero live. The second adds a completion while the exporter is stopped. Verify 1,080 recovered with zero live usage at all five destinations. A fresh step must then add only 1,080 live. See the [load exercise](../docs/qualification.md#opencode-operating-checks) for resource and outage checks.

Run `python3 examples/verify.py --grafana-home /usr/share/grafana --recovery` in the isolated environment above. After the regular file checks, the script stops the exporter, appends duplicate synthetic usage while it is offline and restarts with the same checkpoints. The recovery panels should show 1,105 Claude tokens, 37 Codex tokens and 531 agy tokens, with zero live usage. One undated and one stale Claude row remain excluded. The script compares both [recovery metrics](../docs/metrics.md#restart-recovery) across all five destinations. This mode also checks the restored Antigravity amount. When that bucket switches to a fraction and another is disabled, the ratio panel changes and the last absolute gauge disappears across all five destinations. The test also drops a known reset at an unchanged weekly balance and checks that only the reset disappears. A replacement Codex file carries a fork cutoff but omits its parent ID. Its copied 80 → 100 snapshots must produce two inheritance exclusions, zero additional usage and no restored Codex quota at all five destinations. The next fixture establishes a parent baseline of 80 and appends a truncated fork header. Totals of 100 and 115 must add two more exclusions, no live tokens and no child quota. The test uses file readers and ends automatically.

To exercise a binary upgrade, add `--upgrade-from /path/to/previous/agent-usage-exporter --binary /path/to/candidate/agent-usage-exporter` to the recovery command. Use two verified local builds that support the same fixture. The previous executable creates the live state and quota snapshots. After it exits, the candidate runs `doctor` against that profile and reuses the checkpoints. Both restart modes finish by appending the same new Claude request twice and checking a single live increment of 1,105 tokens at all five destinations. Only the temporary profile is used.

Add `--rotation-retry` to the three-agent `--recovery` test to force a checkpoint failure in the temporary SQLite database. The replacement includes an older record and an unfinished one. After the failure, the harness finishes that line and appends a fresh request twice. The collector should report down until writes succeed. Live Claude usage must stay at 1,105 during the outage, then reach 2,210. Recovery must stay at 1,105. The script checks all five outputs.

### Reader load

On an isolated Linux host, run `python3 examples/reader-load.py /path/to/before /path/to/after` with two local release executables. The trial alternates their order across six runs of each fixture. It times a synthetic file append through the first healthy scrape showing 80 output tokens and one suppressed duplicate. It also leaves an unfinished 1 MiB row idle for five seconds in the first pair. See the [measurements and limits](../docs/qualification.md#live-file-retries-and-delivery).

### Pricing, efficiency and alerts

The [invented table](prices.toml) is for the synthetic Claude model. The expected estimate is USD 0.00225 across 400 input, 600 cache reads, 25 cache writes and 80 output. The harness checks each component and the other agents' unpriced usage at all five destinations. The cache panel divides Claude cache reads by classified input including reads and writes. The [coverage gauge](../docs/metrics.md#token-consumption) gates the ratio. With a complete input breakdown the example shows 600 / 1,025 (58.5%). Zero denominators and independent native Claude streams show Unknown. In automated file mode the final check appends one request without a cache creation count and verifies that the ratio disappears even though all three token series still exist. The interactive `--hold` run leaves the example totals intact.

The harness loads [advisory rules](alerts.yml) for reader failure, missing quota freshness, dropped pushes and [usage notifications](#usage-notifications). Test the firing and recovery cases with `promtool test rules examples/alerts-test.yml`. A silent provider with a readable input is healthy. A provider without any quota observation has unknown support and does not trigger the stale quota alert. Monitor the scrape target separately if the exporter itself can disappear. The example has no notification receivers.

## Try the synthetic month

`agent-usage-exporter demo` generates 30 days in private temporary storage, imports twice, then replays delayed batches from two simulated installations into another SQLite database. It uses the hybrid delivery code with a local destination. The [separate PostgreSQL tests](../ci/verify-postgres) exercise real database connections. No CLI account or login is needed. Expect 32 events and 33,511 tokens after 62 delivered revisions. Keep the dataset for inspection with the commands below.

```sh
agent-usage-exporter demo --directory lab
cd lab
agent-usage-exporter discover --claude claude.jsonl --codex codex.jsonl --agy agy.jsonl --conversation example
agent-usage-exporter doctor
agent-usage-exporter explain --key-file demo.key --account demo --prices prices.toml --daily
agent-usage-exporter serve --config exporter.toml
```

The duplicate Claude history counts once, contributing 32,400. Codex contributes 1,080 after a repeated snapshot, and agy contributes 31. The fixture includes a quota reset and repeated reading. The live process establishes a fresh baseline. A historical import never becomes a live spike. The [offline harness](offline.py) also requires strace and checks that the demo attempts no provider directory or network access.

## Optional Compose lab

Use an isolated Linux host with Docker Compose v2. Load the [private image archive](../CONTRIBUTING.md#verification-and-private-delivery) for the host architecture. From the repository root, set the local image tag, create a fresh lab and start the [example](compose/compose.yaml).

```sh
export EXPORTER_IMAGE="localhost/ai-exporter:$(git rev-parse --short=12 HEAD)"
export DEMO_UID="$(id -u)" DEMO_GID="$(id -g)"
export DEMO_DIR="$(mktemp -d)"
agent-usage-exporter demo --directory "$DEMO_DIR"
docker compose -f examples/compose/compose.yaml up -d
python3 examples/check-demo.py "$DEMO_DIR"
```

Open [the local Grafana dashboard](http://127.0.0.1:3000/d/agent-live). The verification script appends a synthetic row twice and checks Claude output going from zero to 80. Grafana permits anonymous viewing in this disposable example. Only Grafana is published on the host loopback interface. Prometheus and the exporter share its network namespace. Never mount actual session roots. The optional `--profile postgres` adds a dedicated ephemeral PostgreSQL server without TCP, using local trust on a volume shared with the exporter. Keep the volume private to the lab. No automatic synchronization runs.

Use `docker compose -f examples/compose/compose.yaml --profile postgres down -v` when finished with the disposable containers and their volumes. The private bind-mounted fixture directory remains on the host. Use a new one for each run.

### Usage notifications

The [Prometheus rules](alerts.yml) use local defaults for evaluation. Tune these examples to the workload before enabling delivery.

| Alert | Default condition |
| --- | --- |
| AgentQuotaLow | A fresh, enabled meter stays below 15% for two minutes. Real zero counts. Stale and disabled values cannot trigger this rule. |
| AgentEstimatedCostHigh | Priced usage increases by over USD 5 during the past hour for two minutes. Unpriced usage is absent. For actual spending use the [statement budget check](../docs/financial.md#statement-budget-alerts). |
| AgentUnusualConsumption | The five-minute rate stays above 50 tokens/s and three times a positive preceding one-hour baseline for three minutes. At least one baseline series needs 30 samples. |

Cost and rate alerts group by job, instance and agent. The rate adds classified and unclassified counters only. Never add provider subsets, reported totals or recovered history. The preceding hour ends five minutes ago. A cold start or sparse history can delay detection. Use one authoritative scrape per exporter. Scrape aliasing and long gaps can distort rates.

Run `promtool check rules examples/alerts.yml`, `promtool test rules examples/alerts-test.yml` and `amtool check-config examples/alertmanager.yml`. The existing demo has no notification receivers. For opt-in delivery, merge only the desired child route, interval and receiver from the [Alertmanager example](alertmanager.yml) into a private test configuration. Keep existing routes. Configure Prometheus to use that Alertmanager. The example assumes a trusted webhook listening on its loopback port 19193. It groups alerts by source and window, waits 15 seconds, repeats after an hour, mutes 22:00–07:00 Chicago time and sends resolutions. Labels can identify machines. Do not forward private reports. Remove the added route and rules to roll back. Alerts never terminate a job or switch accounts.

Prometheus 3.17.0 passed synthetic threshold, warmup, firing and recovery checks. With Alertmanager 0.35.1, an isolated loopback receiver got one firing and one resolution for each alert despite duplicate inputs. That delivery trial shortened grouping delays to one second and disabled quiet hours. No external destination was contacted. See [Prometheus alerting rules](https://prometheus.io/docs/prometheus/latest/configuration/alerting_rules/) and [Alertmanager routing](https://prometheus.io/docs/alerting/latest/configuration/).
