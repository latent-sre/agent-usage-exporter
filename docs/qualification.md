# Release candidate measurements

Unless dated separately, the synthetic benchmarks below ran on a Linux x86-64 VM on 2026-12-12. The VM reported Ubuntu 26.04.1, 10 vCPUs and 18.96 GiB of memory. The [installed CLI checks](#installed-cli-checks) and [earlier Antigravity check](#antigravity-cli-provider-check) used real clients. The release build used Rust 1.100.1. Database and source files were on the same virtual disk. The tests did not evict the OS page cache.

## Public v0.2.0 RC3 release

The [public prerelease](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.3) was published on 2026-12-22 UTC. Both Linux packages passed on the first attempt of the [tag build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/51063784860). The [registry preflight](https://github.com/latent-sre/agent-usage-exporter/actions/runs/51062330813) and [staging run](https://github.com/latent-sre/agent-usage-exporter/actions/runs/51065263867) passed on the same revision.

Use an independently trusted copy of these values for the [public download checks](release.md#public-v02-rc3-download). The unsigned manifest covers eleven files including the image reference.

| Item | Verified value |
| --- | --- |
| Git revision (`REVISION`) | `4c67b47b6e843662792393210f14a23a664f3611` |
| SHA-256 of `SHA256SUMS` (`MANIFEST`) | `b472cb77b02d0f1e0ae8de97fe21e4b401099245988607490cc182144de3e375` |
| [Multi-platform image](https://github.com/latent-sre/agent-usage-exporter/pkgs/container/agent-usage-exporter-public) | `ghcr.io/latent-sre/agent-usage-exporter-public@sha256:0fd1d0b177371d3af7cb59da2ff461fd96e7f8e499561b74dd4907dfd9b5ba58` |

The [publication and download jobs](https://github.com/latent-sre/agent-usage-exporter/actions/runs/51065884817) verified both Linux architectures on native runners. Each downloaded all twelve files and pulled the image by digest without credentials. The native and container demos each returned 32 synthetic events and 33,511 tokens on both amd64 and arm64.

A separate anonymous download matched the local assembly of the tagged artifacts with Skopeo 1.13.3 byte for byte. Both platform manifests matched the public registry. Each dependency inventory covered all 264 locked packages. Both native archives matched the [tested main build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/51061288049), including the executables and third-party notices.

## RC3 release and rollback trial

On 2026-12-20 UTC, the [main build at b89b4f3](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50582311724) supplied both native Linux packages for an offline trial. These were development artifacts. No RC3 tag, upload, registry operation or deployment was part of this trial.

- Checked the GitHub artifact ZIP digests, file inventories, source revision, workflow, attempt and lockfile hash. Independently verified the [RC2 manifest and revision](release.md#unsigned-private-candidates) for the previous installation.
- Assembled both Docker archives into a local OCI index. Exercised the anonymous download helper with a local substitute for the release URLs. The manifest covered eleven files. Changing the amd64 archive caused rejection before extraction.
- The amd64 and emulated arm64 binaries each reported 32 synthetic events and 33,511 tokens. The corresponding binaries unpacked from the image layers matched byte for byte and produced the same totals. The [hosted verification](../.github/workflows/verify.yml) runs Docker natively on both architectures.
- In the [RC2 upgrade and rollback exercise](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback) both architectures recovered 80 tokens without live credit. A new burst added 20,480 live tokens. Restoring the RC2 checkpoint recovered 20,560 with zero live credit. The next 80 appeared once. These overlapping recovery totals cannot be added.

The [public release record](#public-v020-rc3-release) covers the subsequent tag build and anonymous downloads.

## RC3 preflight at e52dd6c

On 2026-12-22 UTC, both Linux archives from [main build
`e52dd6c`](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50589565510)
passed the offline rehearsal. Each SBOM matched all 264 locked packages.
The notices were reproducible and the image executables matched the
native downloads byte for byte. Both demos reported 32 events and 33,511
tokens. The RC2 checkpoint upgrade and rollback repeated the results
[above](#rc3-release-and-rollback-trial) on amd64 and emulated arm64.

GitHub reported private vulnerability reporting enabled to both the owner
and a contributor. The [read-only registry preflight](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50983153250)
passed on the same main revision with no tag run supplied. The download
job was skipped. The [subsequent release checks](#public-v020-rc3-release)
covered the tag build, registry write, public image access and anonymous downloads.

## Antigravity CLI 1.6.1

On 2026-12-22 UTC the [RC3 amd64 archive](#rc3-preflight-at-e52dd6c)
observed two authorized turns in fresh, isolated workspaces on Linux.
The signed-in CLI used synthetic prompts. Each exporter started with an
empty source. The measurement stack ran on an isolated network with
Alloy 1.23.0, Prometheus 3.17.0, Grafana 13.4.0 and Collector 0.167.0.
Each row matched the authenticated scrape, Prometheus, provisioned Grafana
panel queries and separately decoded OTLP HTTP and gRPC points.

| Turn and input | Input | Cache read | Output | Accounted tokens |
| --- | ---: | ---: | --- | ---: |
| Print, watched planner step | 11,375 | 0 | 32 inclusive | 11,407 |
| Same print turn, final JSON in a separate profile | 11,375 | 0 | 2 output and 30 reasoning | 11,407 |
| Interactive, watched planner step | 11,519 | 0 | 35 inclusive | 11,554 |

Use one representation per turn. The print-mode result already includes
thinking in output. The transcript does not justify splitting that value.
Feeding the final result twice produced one suppressed duplicate across
all five checks. Restarting each profile with its own checkpoint added
zero live and zero recovered tokens at the scrape.

Separate SQLite imports accepted one event for each input above. Repeating
each import read zero rows. A fresh [history comparison](history.md#compare-a-fresh-import)
found zero token difference and no changes to the credited events.

At interactive startup, a temporary [status line](preview.md#antigravity-cli-quota)
captured four fractions and two reset times without a model request.
The other two reset times stayed absent. All five destinations matched
balances, availability, disabled and exhausted flags, window durations
and resets. After 300 seconds without a fresh observation, all four
availability gauges read zero and the balance and reset series disappeared.
These turns exercised explicit zero cache reads. Nonzero cache reads,
disabled pools and absolute balances still have synthetic coverage only
for this version.

## History recheck after RC2

On 2026-12-19 the [published RC2](#private-v020-rc2-release) Linux amd64 binary wrote synthetic SQLite ledgers. The RC3 source build used Rust 1.100.1 and static musl. The [recheck](history.md#compare-a-fresh-import) verified the original and a separate replay. The original databases stayed byte-identical. These measurements do not estimate omissions in a particular installation.

| Synthetic case | Stored | Fresh import |
| --- | --- | --- |
| Codex with a contradictory intermediate reading | 10 tokens, two ambiguous rows | 30 tokens, one ambiguous row, partial coverage |
| Same sequence without the contradiction | 30 tokens | 30 tokens, no event changes |
| Deleted 20-token event | Zero credited | 20 tokens, saving blocked by deletion |
| 20,002 Claude fragments | 10,001 disputes | 10,000 credits totaling 10,800,000 tokens and one unresolved dispute |

To reproduce the first two cases, use the [sparse fixture](../tests/history/recheck.rs) with initial total 100 on RC2. The next readings show input 50 and output 20 separately. A total of 110 cannot cover simultaneous increases to 60 and 30. Omit that reading for the control. The final two readings show input 50 with output 40 and 50 at totals 120 and 130. A full replay replaces one event identity with two. A second import of the saved copy read zero rows.

The Claude trial paired 10,000 requests with identical 1,080-token usage on consecutive days. The last pair differed by one token. In one run on a temporary memory filesystem the preview took 4.24 seconds and the separate save took 4.55 seconds. The [live rotation exercise](../examples/README.md#sparse-codex-counters) retained 1,261 tokens when only 30 remained on disk. The raw scrape, Prometheus through Alloy, Grafana and decoded OTLP HTTP and gRPC stayed in agreement.

Run `cargo test --locked --test history recheck::` for local regressions and `./ci/verify-postgres` for direct and hybrid previews. In the [paired cache test](../tests/history/append.rs), two otherwise identical reports at `be206a2` differed in `last_import` by one second. A controlled delay confirmed that both counts and verification manifests matched. Checking each timestamp within the trial interval allowed the delay and still rejected an injected one-token difference.

## Ordered append and settlement checks

On 2026-12-19 a synthetic release-build trial against `ac23225` supplied 100 total tokens, followed by 20 input and 10 output growth while the total was missing. A return at 120 left partial coverage. A return at 130 kept all 50 measured tokens across the three segments. SQLite, direct PostgreSQL and hybrid delivery agreed for all six arrival orders using independent source windows or replicas. The [older-ledger checks](../tests/history/reconciliation.rs) also cover a cache-read increase while input is missing. The new verifier rejected all four contradictory two-file projections created by the old binary and accepted all four consistent controls without rewriting the totals. Alternating binaries on one SQLite history produced 60, 80, 100 and 120 tokens.

The [incremental trial](../examples/README.md#sparse-codex-counters) compared the same synthetic SQLite data on a temporary memory filesystem. For each pattern, eight fresh processes appended one row each after 16,384 increments. A ninth append recorded positional reads. All runs verified 327,860 tokens. Host load and SQLite page layout affect these numbers. This measures local appends only.

| Pattern | Median ms before → after | Process `pread64` calls before → after |
| --- | ---: | ---: |
| Total and output | 4.05 → 3.78 | 42 → 45 |
| Steady input and output | 4.14 → 3.85 | 41 → 46 |
| One early change | 138.72 → 4.78 | 13,017 → 44 |
| Repeated changes | 165.18 → 4.50 | 24,711 → 44 |

The [OpenCode trial](../examples/README.md#opencode-and-codex) with `--stale-step` checked the raw scrape, Prometheus through Alloy, Grafana and decoded OTLP HTTP and gRPC. A stale completion contributed zero while the equal-time control contributed 1,080. Repairing the same row in place added 1,080 once. Alongside Codex's 80, the dashboard and replayed histories agreed on 2,240 tokens. Restart recovered 1,080 with zero live usage before a fresh step added another 1,080.

## Separate Codex components

On 2026-12-19 the [allocation test](../src/tokens/tests/allocations.rs) exposed a contradiction at `06da531`. Run `cargo test --locked sparse_histories_agree` to reproduce the check. It distributes up to three tokens among uncached input, cached input, visible output, reasoning and an additional reported amount. It tries each partial reading from one shortest history for each of 909 reachable sets of allocations. When the total is missing, a larger allocation might be valid, so the test skips rejections that the bound alone cannot establish. A separate local run with a five-token limit covered 16,961 sets. These are bounded synthetic checks.

The [restart fixture](../tests/common/sparse.rs) originally counted ten of 30 output tokens. The revised [monitoring test](../examples/README.md#sparse-codex-counters) retained all 30 and measured a reported delta of ten on the final pair. Raw Prometheus, Prometheus via Alloy, Grafana and decoded OTLP HTTP and gRPC agreed. Replaying the same history read zero rows.

The [three-window trials](../tests/history/reconciliation.rs) covered separately observed parents, a switch from output to total and a joint limit on cache reads and reasoning. The old build accepted all 54 inconsistent orders across SQLite, direct PostgreSQL and hybrid delivery. The revised build flagged all 54 and accepted all 54 consistent controls. Verification on 36 SQLite ledgers created by the old binary rejected 18 contradictory histories, accepted 18 controls and left the files byte-identical.

## Interrupted counter and report checks

On 2026-12-19, a synthetic Codex session with one extra output-only row let an impossible total displace the reader baseline at `597835e`. The next three valid readings were rejected and the result was 40 tokens. With the updated checks the [same input](../tests/common/sparse.rs) produced 20 input and 40 output, matching the control without the impossible row. A single `invalid_total` rejection explains partial coverage. Raw Prometheus samples, Prometheus via Alloy, Grafana and decoded OTLP HTTP and gRPC agreed. History replay added zero live usage.

At the returning total, all 27 integer candidates from 129 to 155 were checked with and without the extra row, both in one import and across two processes. The first acceptable value was 150 in all four runs. Across independent SQLite windows, direct PostgreSQL and hybrid delivery, the [three-segment cases](../tests/history/reconciliation.rs) reported partial coverage for 36 contradictory orders and full selected-input coverage for 36 consistent controls. This includes input returning after cache-read growth. These results do not establish the frequency of sparse data on a real account.

A daily report returned 50,000 groups and rejected the 50,001st distinct group with a date-range diagnostic. The [forecast checks](../tests/forecast.rs) interrupted both earlier histories on a positional array, preserved both on a named future timestamp and kept an unrelated history when damage was confined to one named meter.

## Sparse Codex accounting

On 2026-12-19 the [counter tests](../src/tokens/tests.rs) exercised all 21,952 triples of valid field selections across five independently omitted counters. Cache writes stayed at zero. On the earlier build a contradictory partial snapshot displaced the baseline and the [synthetic import](../tests/history/reconciliation.rs) retained 20 of 120 tokens. The corrected import retained 80 inclusive output and 40 unclassified. Two separate 30-token claims with overlapping input previously added 60. Both import orders now retain the first 30 and flag the other claim. Three separately imported segments proving 100 uncached, 20 cached, then 110 inclusive input were each compatible in pairs. Together they require at least 120 input. All six import orders flag the last contradictory claim and all six accept exactly 120, both with a single primary counter and with a change from output to total. The PostgreSQL tests also exercise all six delivery orders of an original, a correction and a suppression with lost acknowledgments.

An upgrade test used the release binary from `a3ea577` to create each ledger in both arrival orders. The [verifier](../src/history/intervals/mixed.rs) flagged the 60-token projection with overlapping input and a 50-token projection on different primary counters that combined 90 input and at least 50 output into 120 total. It accepted the same 50 credited tokens with a consistent total of 140. All six reports stayed unchanged.

The [sparse stack check](../examples/README.md#sparse-codex-counters) matched 1,151 reported before the offline replay and 1,231 after the duplicated 80-token append. The ledger, raw scrape, Prometheus, Grafana query and decoded OTLP HTTP and gRPC outputs agreed. A separate restart from `a3ea577` recovered 1,105 Claude, 37 Codex and 531 agy tokens with zero live credit. These are synthetic results.

The [paired SQLite trial](../examples/README.md#sparse-codex-counters) compared Linux amd64 release builds of `a3ea577` and the [ordered reservation checks](../src/history/intervals/append.rs) using Rust 1.100.1 on the VM described above. Each median covers six fresh processes per phase and revision, alternating build order with synthetic data and warm OS caches. Times include process startup. Each import counted 81,920 tokens for 4,096 increments or 24,000 for 1,200 increments. Idle runs read zero new rows.

| Field coverage | Increments | Import before → after (ms) | Verify before → after (ms) | Idle import before → after (ms) |
| --- | ---: | ---: | ---: | ---: |
| Detailed | 4,096 | 1,450.4 → 671.0 | 104.2 → 107.8 | 16.3 → 8.8 |
| Alternating input coverage | 4,096 | 1,451.0 → 671.6 | 105.4 → 107.8 | 16.0 → 5.0 |
| Total only | 4,096 | 1,145.0 → 660.4 | 99.7 → 99.1 | 10.3 → 8.6 |
| Total and output only | 4,096 | 1,456.3 → 662.9 | 100.9 → 97.7 | 8.4 → 10.3 |
| Mixed primary counters | 1,200 | 1,423.7 → 217.9 | 28.7 → 33.8 | 10.7 → 2.5 |

The build in that trial reused ordered evidence only within the transaction holding the account lock. Each pair of mixed intervals requires a shared increasing counter and compatible bounds. Verification took an additional 5.1 ms on the mixed fixture to check active intervals across counters. Short idle timings varied in both directions. Returning fields, out-of-order observations and disputed intervals can still require more database pages. These local measurements do not establish PostgreSQL or remote performance.

A separate [incremental trial](../examples/README.md#sparse-codex-counters) with a temporary memory filesystem measured the partial-counter regression identified during review of `3ec1303`. The old lookup kept reading earlier pages for fields the session never supplied. With only total and output present, one preceding endpoint now suffices. A returning input counter still requires checking earlier evidence. The [regression test](../src/history/intervals/append.rs) checks both cases.

| Prior increments | Median single append before → after (ms) | Separate append before → after (`pread64` calls) |
| ---: | ---: | ---: |
| 1,024 | 10.74 → 3.02 | 340 → 36 |
| 4,096 | 28.02 → 2.95 | 1,261 → 38 |
| 16,384 | 108.84 → 2.98 | 13,075 → 42 |

The counts include all positional reads by the process. SQLite page layout and caching can change the exact numbers. The [hybrid test](../tests/history/reconciliation.rs) also verified 774 intervals across all three primary counters. Local SQLite and PostgreSQL agreed on 11,610 tokens after 127-entry deliveries. A second sync acknowledged zero.

## Alternating SQLite sessions

On 2026-12-19, the [multi-source trial](../examples/README.md#sparse-codex-counters) compared a release build of `597835e` with the bounded session cache. Each pair used a copy of the same synthetic ledger on a temporary memory filesystem. Both sessions were primed before timing. Eight rounds gave 16 single-row imports per build, alternating build order by round. Separate fresh processes measured `pread64` counts while switching sessions and immediately after a Claude import in the same account. Read calls include process startup. They do not measure physical disk reads.

| Initial increments per session | Fields | Alternating median ms before → after | Reads on switch | Reads after Claude |
| ---: | --- | ---: | ---: | ---: |
| 4,096 | Total and output | 3.08 → 3.01 | 45 → 45 | 46 → 46 |
| 4,096 | Input and output | 22.77 → 2.98 | 1,807 → 45 | 1,797 → 41 |
| 4,096 | One early change | 42.16 → 3.09 | 3,323 → 43 | 3,310 → 41 |
| 16,384 | Total and output | 3.10 → 3.04 | 46 → 46 | 48 → 48 |
| 16,384 | Input and output | 52.40 → 3.33 | 17,384 → 44 | 17,353 → 44 |
| 16,384 | One early change | 139.19 → 3.39 | 34,202 → 52 | 34,081 → 44 |

Each run verified either 164,340 or 655,860 tokens including 80 from Claude, zero conflicts and zero rows on idle directory replay. The [transaction tests](../tests/history/append.rs) also check eviction, rollback, damaged cache contents and an unrelated insert. Across 96 paired synthetic histories, all 1,056 admissions matched a control that discarded cached evidence before the candidate import. These measurements cover local history only. They do not predict live reader latency, the hit rate above the session limit or PostgreSQL performance.

## SQLite read budget

On 2026-12-19 the [single-build check](../examples/README.md#sqlite-read-regression-check) flagged four appends that reread history on the release build of `61fcbda`, before the session cache fix. With two sessions of 4,096 increments each, fresh imports without a reported total took 1,788–3,803 positional reads after switching sessions or adding a Claude credit. Repeating the same check with a static amd64 build of `06da531` took 39–45 calls across all nine appends. A separate comparison of two GNU release builds on the same data measured 3,602 → 43 reads on the session switch after an early change of primary counter. All builds verified 164,260 tokens in every pattern. These synthetic trials used six timed rounds on a temporary memory filesystem. The limit leaves room for startup and SQLite page layout differences while detecting the observed history scans. It does not measure physical I/O or impose a latency target.

Following [SQLite’s approach to testing optimizations in section 9](https://sqlite.org/testing.html), the [paired CLI test](../tests/history/append.rs) compares 24 synthetic histories. The two copies of each history share a disposable key. One copy discards the optional SQLite cache between Codex imports. Each pair must agree on every import decision, idle replay, verification manifest and report. The test covers in-order and out-of-order files, a change of primary counter, a missing input reading, conflicting cache-read evidence and unrelated writes.

## Native cumulative input after RC3 preparation

On 2026-12-19, synthetic Linux amd64 tests with Rust 1.100.1 reproduced three failures on `cf2605a`. The [histogram tests](../tests/live/histogram.rs) observed zero output tokens after an empty baseline and an 80-token observation, and 180 unexpected tokens when the sum rose from 120 to 300 while one bucket lost an observation. The [counter test](../tests/live.rs) also showed that a zero-duration baseline of 100 could be replaced by 90 with the same start.

The corrected receiver counted the first 80 once, rejected the conflicting histogram and credited 80 from the corrected sum of 200. The counter retained 100 and credited 80 at 180. The [Codex stack exercise](../examples/README.md) with the local release build matched 1,000 inclusive input, 80 inclusive output and a separate 1,080 reported total at the raw scrape, Prometheus, Grafana and decoded HTTP and gRPC outputs with both Collector and Alloy senders. These checks establish [receiver behavior](preview.md#native-claude-opt-in). They do not establish which client versions send empty histograms.

## Live file retries and delivery

On 2026-12-19 the isolated [rotation exercise](../examples/README.md#restart-recovery) timed out on `a3ea577` after a failed cursor write absorbed the next append into the baseline. With the updated reader, the raw scrape, Prometheus through Alloy, Grafana panel queries and decoded OTLP HTTP and gRPC outputs agreed. An upgrade recovered 1,105 Claude, 37 Codex and 531 agy tokens with zero live usage. A fresh duplicated request added 1,105 live Claude tokens. Rotation, a failed write and a second duplicated request brought that to 2,210, leaving recovery unchanged.

The [file tests](../tests/live/recovery.rs) also killed the process after rejecting an append to the original file. The next start recovered 80 once with zero live credit. The [delivery tests](../tests/live/delivery.rs) filled the HTTP queue while gRPC delivered the new 80. A one-second retry hint let the original HTTP request and final cumulative snapshot finish. A 60-second hint exceeded the shutdown budget and the process exited unsuccessfully without an early retry. These tests do not cover a crash between commit and delivery.

The [reader trial](../examples/README.md#reader-load) compared Linux amd64 release builds of `a3ea577` and the [buffered reader](../src/reader.rs) with Rust 1.100.1, a temporary memory filesystem, isolated loopback, a 50 ms poll interval and a scrape roughly every 10 ms. Each median covers six synthetic runs per revision in alternating order. The padded non-usage rows below precede two copies of a single 80-token event. Timing includes writing the fixture. The read column measures process-wide logical bytes from `/proc/PID/io` (`rchar`). Physical storage traffic can differ.

| Rows × bytes | Logical bytes read before → after | Append to scrape before → after (ms) | Peak RSS before → after (KiB) |
| --- | ---: | ---: | ---: |
| 131,072 × 32 | 235,554,001 → 4,329,948 | 642 → 104 | 15,864 → 14,934 |
| 32,768 × 256 | 63,474,601 → 8,422,876 | 208 → 69 | 15,918 → 14,948 |
| 2,048 × 16,384 | 33,571,836 → 33,571,836 | 150 → 73 | 15,834 → 14,828 |

In the five-second idle sample with an unfinished row, both builds read zero additional bytes. The process used two CPU ticks before and one after. A single short idle sample cannot establish a CPU saving. These are local synthetic measurements. The [operating limits](preview.md#recovery-boundaries) still apply.

## v0.2 RC3 preparation

On 2026-12-18 UTC the [merged source](https://github.com/latent-sre/agent-usage-exporter/commit/a88be37b4c17a1d39ddf8cb2b097e185b7b9defe) matched the combined [accounting](https://github.com/latent-sre/agent-usage-exporter/pull/38) and [dashboard](https://github.com/latent-sre/agent-usage-exporter/pull/39) branches. The checked version step on that commit produced tree `1a24b2ccadedbbbbd040ff51e8f285c6364a0aac` before documentation edits.

The local packages used tree `ef19db156e9578215f4bbbcb6d747f647401be84`. Only the browser test differed. Commit `4646ffc` made it wait for the first file status when a quota failure arrived earlier. Chromium and Firefox passed against the same executable with normal startup and a deliberately delayed file result. Verify the approved revision and downloads separately before installing.

| Exercise | Observed result |
| --- | --- |
| Verification | Linux amd64 with Rust 1.100.1 passed 192 regular tests, 27 disposable PostgreSQL tests and 192 static musl tests. Formatting, Clippy, rustdoc, lint, dependency checks and package checks passed. |
| Claude history | In 20,002 synthetic rows, RC2 excluded every pair as disputed. RC3 counted 10,000 matching pairs once for 10,800,000 tokens and excluded the one unequal pair. A repeat import read zero rows. On Linux amd64 the local static build used 12.04 MiB peak RSS for this import. Corrections and both replica delivery orders preserved the time range in separate tests. |
| Isolated history rebuild | The synthetic RC2 ledger and its online backup each held 1,611 tokens. A fresh ledger recovered 1,080 Claude tokens and 80 Codex tokens. Antigravity stayed unchanged and one disagreement remained excluded. A second pass preserved the new digest. Restoring the backup reproduced the RC2 digest and report. |
| Codex and OpenCode | The [mixed fixture](../examples/README.md#opencode-and-codex) ignored copied context. One Codex child contributed 80 tokens and two OpenCode routes contributed 1,080 each. Scrape, Prometheus through Alloy, Grafana and decoded OTLP HTTP and gRPC agreed. SQLite, direct PostgreSQL and hybrid replay each retained 2,240. Restart recovered 1,080 with zero live, then a fresh completion added 1,080. |
| Browser and reports | Firefox and Chromium passed with the legacy request blocked. A renewed rolling meter reached 93% while the weekly meter stayed at 70%. Missing evidence withheld projections and comparisons. A synthetic 31-day statement case retained 33,480 tokens, 66,650,000 nanodollars of estimated usage and $19.90 net. |
| Recovery | The [paired upgrade](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback) from published RC2 recovered 80 with zero live. A burst added 20,480. Restoring the older checkpoint recovered 20,560 with zero live. The next duplicate pair added 80 once. Both platforms passed, with QEMU for arm64. |
| Packaging and recording | A separate offline consumer verified the complete SHA-256 inventory. Both demos returned 32 events and 33,511 tokens. The recorder’s 4 MiB limit changed health from 1 to 0 across all five outputs while the current quota continued to 45%. |

## Private v0.2.0 RC2 release

The [private prerelease](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.2) was published on 2026-12-18 UTC from [`f11616f1b026699448fc8233da188fb471a4be29`](https://github.com/latent-sre/agent-usage-exporter/commit/f11616f1b026699448fc8233da188fb471a4be29). The [approved main run](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50202077581), [registry preflight](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50204006653), [tag build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50204140886) and [promotion and native download checks](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50205342514) passed.

Use the [installation checks](release.md#unsigned-private-candidates) with an independently trusted copy of this record. The unsigned manifest covers eleven files, including the registry digest. A separate authenticated download matched all twelve GitHub asset digests and the local assembly of the tag build with Skopeo 1.13.3.

| Download | SHA-256 |
| --- | --- |
| `SHA256SUMS` | `23ed8c54434077eb76b75b623451997e8d8acc2222d164d8564c6d1c04dd6bb0` |
| `ai-exporter-linux-amd64.tar.gz` | `f3973469adbc691b5059078bfb310665d62a27b49dddf8e6398156c07c8f92f8` |
| `ai-exporter-linux-arm64.tar.gz` | `efdf9426ed480a9202f049b22870e60bd8361395a586d05aa0aec06dcaeb41b2` |
| `ai-exporter-linux-amd64.docker.tar` | `fc733f5a32c3a9b799bb0254141ab26408b7e7d40f9f4269a64e823f12a6e422` |
| `ai-exporter-linux-arm64.docker.tar` | `52c982e212b9774227a8e9b84ae783a8ddb4ec3515461f2e627eef36c97f34ee` |

Pull the multi-platform image by its index digest, `ghcr.io/latent-sre/agent-usage-exporter@sha256:996f7adf173a0e32796cd61c89d6b46ac3086886a25593a585b8df480aed43dd`. GHCR denied anonymous access. The native Linux amd64 and arm64 jobs each pulled by digest and ran the native and container demos. All four runs returned 32 synthetic events and 33,511 tokens. Both inventories covered all 264 package and version pairs in the lockfile.

The native archives from the approved main and tag builds matched byte for byte. The Docker archives differed. The image configurations differed only in creation timestamps, including the history entries. Layer contents, file modes, ownership and links matched. Use the tag build’s archive checksums above to verify downloads.

The [checkpoint exercise](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback) used v0.1 RC1 and the matching RC2 executables on Linux amd64, with QEMU for arm64. Both upgrades recovered 80 synthetic tokens with zero live usage. A burst added 20,480 live. Restoring the old checkpoint recovered 20,560 with zero live usage. A repeated new request added 80 once. The original configuration matched byte for byte after rollback.

## Private v0.2.0 RC1 release

The [private prerelease](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.1) was published on 2026-12-17 UTC. Its source is [f8ef2ce](https://github.com/latent-sre/agent-usage-exporter/commit/f8ef2ce46dd01d5a1984c6074b9bd26a9119e665). The [approved main run](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50093810712), [registry preflight](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50094245779), [tag build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50095243001) and [promotion and native download checks](https://github.com/latent-sre/agent-usage-exporter/actions/runs/50096918319) all passed.

### Published files

Use the [installation checks](release.md#unsigned-private-candidates) with an independently trusted copy of the recorded revision and manifest hash. The private v0.2 manifest is unsigned. Earlier disposable signature experiments below describe rehearsals only.

| Download | SHA-256 |
| --- | --- |
| `SHA256SUMS` | `28a5642612226616ced52d9ce6a4c32c80a15b1b94eba478b2631e0b58f20a43` |
| Linux amd64 native archive | `bf6f2e7f22decbe593d8d05a3b88299e1958b38658d4a1bc7adf71c0dd88beef` |
| Linux arm64 native archive | `da60c40a8bb2c1aa9bb50457c3dd1099c34a23baea0ce172d6a0e07c8db0c98a` |
| Linux amd64 Docker archive | `acaa60f4a5125b029a831e9dead6c0014241f8f4408b1b5ba051107ebbfdc789` |
| Linux arm64 Docker archive | `18d5994b093818fab9f5c6925a133378ecc4fd7d4d0df862599bb47a0350409b` |

The verified multi-platform image reference is `ghcr.io/latent-sre/agent-usage-exporter@sha256:068420f50d3a21d0e964a3ba259b321db07f9ef7b3a29e070d2fc594348636af`. The image index and Docker archives have different hashes. Use the index digest to pull from GHCR.

A separate authenticated download matched all twelve GitHub asset digests and the local tag assembly using Skopeo 1.13.3. Each inventory covered all 264 package and version pairs in the lockfile. Both executables matched their Docker layers and the corresponding approved main executables. The two native Linux jobs pulled by digest and ran the native and container demos with 32 events and 33,511 tokens each. GHCR denied anonymous access.

### Live checkpoint upgrade and rollback

On 2026-12-17 UTC the [isolated exercise](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback) ran on an Ubuntu 26.04.1 x86-64 VM using Python 3.14.4 and Bubblewrap 0.11.1. The original amd64 run used `check.py` at `94b3a29`. An initial arm64 trial needed a temporary wrapper and an extra sandbox mount. The updated harness (Git blob `56c371128f40aa4f4a550b1e754573cf4d96fd24`) reproduced both runs with the published Linux v0.1 and v0.2 RC1 pairs and 375 synthetic files. The amd64 pair ran natively. The arm64 pair ran through QEMU 10.2.1 with `--emulator`, establishing functional behavior only.

Both versions produced the same accounting results across architectures. Both rejected anonymous scrapes. The v0.1 writer credited a repeated row once after an outage. After forcing that writer to exit with SIGKILL, the test saved its checkpoint and appended an 80-token row. The v0.2 writer recovered 80 with an explicit zero live counter. A burst of 256 new rows added 20,480 live tokens.

Restoring the old checkpoint with the old binary recovered 20,560 tokens with zero live credit. A new repeated request then added 80 live tokens once. The configuration matched its original bytes after rollback. This demonstrates why summing recovery counters across a restored checkpoint overstates usage. The test used an isolated service process. It does not test machine boot, a production account or a historical ledger downgrade.

### Scope of the evidence

The released amd64 executable also matched the earlier hosted binary from [the reviewed version step](https://github.com/latent-sre/agent-usage-exporter/pull/31). On that binary, raw scrape, Prometheus through Alloy, Grafana queries and decoded OTLP HTTP and gRPC agreed on 1,080 recovered OpenCode tokens, zero live and the next 1,080 fresh. A separate arm64 comparison found changes confined to the build ID and compiler metadata. Compare each published archive with its own recorded checksum. Signed-in OpenCode billing, calibrated forecast accuracy and comparison against a real provider statement remain open.

## v0.2 combined rehearsal

### Cross-PR regression checks

On 2026-12-17 UTC the eight proposed changes were combined locally in numerical order on `61ccd6d`. PRs #23 through #30 used `58bf6b3`, `b12c56d`, `6ace6a0`, `6f683f7`, `bf8efcb`, `4989d50`, `3a76824` and `7697575`. Preserving all merges and preserving only #23 and #26 while squashing the other six produced the same development tree `3838ae0074862e62ba762f0b922006a29a670719`. The [version check](release.md#prepare-the-v02-version) refused the standalone preparation branch. In the disposable combined checkout it changed three files, yielding RC1 tree `12be60e998cd0c20b2b43ac519402682e9338df5`. This record was added afterward.

| Check | Synthetic result |
| --- | --- |
| Local verification | 171 regular Rust tests, 25 PostgreSQL 18.7 tests and 20 packaging tests passed. Formatting, Clippy, rustdoc, shell, workflow, license and dependency checks passed |
| Financial coverage | A sparse snapshot with 40 input and 10 output initially withheld the comparison. An independent copy proved 50 tokens worth 60 nanodollars. A single unchanged counter could not establish zero. A compatible earlier baseline widened the interval in both correction orders without changing the corrected 60 tokens |
| OpenCode evidence | Reopening an assistant ID 200 ms later left usage unsettled. A completion one millisecond before creation was rejected. An excluded February step allowed a March comparison while an excluded March–April crossing withheld it |
| Quota | A missing or invalid Go snapshot made readiness return 503. Restoration returned 200. Normal expiry preserved readiness. Forecast preflight rejected missing feeds and overlapping directories. Contradictory readings in either order supplied no backtest evidence. Equal rates of 15 percentage points per hour produced no warning |
| Installation | All 20 packaging tests also passed against simulated RC2 and RC10 version files. The separate consumer rejected a valid signature over only `VERSION`. Fourteen additional signed inventories exercised each single omission, a duplicate, a duplicate hiding an omission and a rename. All failed before extraction |
| Packaging | All 171 Linux amd64 musl tests passed. The static amd64 executable was 17,238,968 bytes and arm64 was 14,813,392 bytes. Each matched its Docker layer. After the fingerprint and eleven-file inventory checks, both extracted demos returned 32 events and 33,511 tokens. Local arm64 used QEMU |
| Cross-PR checks | Chromium and Firefox read an actual authenticated empty March report from the combined exporter. Costs showed $0.00 and a −$20.00 difference, then Unknown on a narrower empty selection and $0.00 after reset. Pricing only OpenAI left all 1,090 disputed tokens unpriced and withheld the difference in both import orders |
| Replay | Raw Prometheus samples, Prometheus through Alloy, Grafana queries and decoded OTLP HTTP and gRPC agreed. Replay added zero live usage. One offline OpenCode completion recovered 1,080 with zero live, followed by 1,080 live on the next completion. PostgreSQL and hybrid replay each preserved 2,240 tokens |
| Recovery and capacity | The 600 completions after the scan sentinel reached 30,000 output tokens in 967 ms and finished the outage exercise at 30,100. The v0.1 RC1 upgrade counted 1,105 fresh Claude tokens once. Hitting the 4 MiB forecast cap dropped recorder health at all five destinations while quota continued updating. A 1.7 s ledger lock withheld the comparison but returned the 80 tokens |

The earlier combined tree `9e3b9eb98169f9aeef1d7a898f588468df241a41` preceded the added unchanged-counter cases. All inputs were synthetic. These local checks used disposable keys. Repeat qualification on the approved main revision before any release.

### Standards and roadmap follow-up

On 2026-12-17 UTC, an isolated rehearsal combined PRs #23 through #30 at `58bf6b3`, `8245110`, `1cae447`, `b126003`, `b7b1c8c`, `ec29006`, `6a42a30`, `f85054d` on `61ccd6d`. The development tree was `3249110cbcf7555ed22d707d7cf7ce1b13b62c70`. The [preparation step](release.md#prepare-the-v02-version) changed only the three version files in the disposable checkout. The resulting RC1 tree was `c3bd103afe93298cc3655fef357c61f1cafee32f`. At rehearsal time both main and the preparation PR retained the development version. These measurements describe proposed code only. Recheck the approved main revision before any release.

| Boundary | Synthetic result |
| --- | --- |
| Verification | Rust 1.100.1 on Linux amd64 passed 159 regular tests, 24 disposable PostgreSQL 18.7 tests and 159 static musl tests. Formatting, Clippy, rustdoc, lint, license and dependency checks passed |
| Accounting | A rejected 51-token output could not supply a service for a 50-token original corrected to 60. A compatible copy filled missing evidence. Conflicting services left 1,090 corrected tokens under unknown in either order. Account reassignment previews preserved model, agent, provider and global totals |
| Period coverage | A fully covered empty month returned estimate zero and a difference of −20,000,000,000 nanodollars. The tests required explicit confirmation for retirement, preserved earlier gaps and reactivated the input on import. A synthetic $3,000 estimate against a $200 bill showed 15× without claiming savings |
| Distribution | The amd64 executable was 17,238,968 bytes and arm64 was 14,830,288 bytes. Both matched the Docker layers. A separate consumer verified a simulated fingerprint, accepted the corresponding signature and rejected both a changed manifest and the same manifest signed by a second key. Both extracted demos gave 32 events and 33,511 tokens. Local arm64 used QEMU |
| Workflow | Chromium and Firefox matched the 33,511-token demo, workload filtering, empty history, missing values, a Chicago daylight-saving boundary, downloads and a 35% quota. The integrated dashboard matched the recorded $19.90 net and a sustainable pace of 3.5 points per hour |
| Replay | The scrape, Prometheus through Alloy, Grafana and both decoded OTLP transports agreed. SQLite, direct PostgreSQL and hybrid each retained 2,240 tokens on replay. A restart with no writes added zero. One offline step recovered 1,080 with zero live. The next step added 1,080 live. The Go trial verified distinct deadlines and independent weekly expiry and renewal |
| Recovery and capacity | The v0.1 RC1 upgrade preserved the hybrid queue through a mismatched protocol. A pending 50 joined 80 once. The live upgrade counted the next 1,105 Claude tokens once. At 4 MiB, recorder health fell from 1 to 0 at all five destinations and live quota still updated to 45%. A 1.7-second database lock omitted the optional financial comparison while the daily API returned the 80 usage tokens |
| Scope | No production key, tag, external publication, provider account or deployment. The release signer still needs independent confirmation by the maintainer. Real subscriptions and forecast accuracy remain unverified |

The same run before the accepted-original fix used tree `2039753f92e25399cba2f00cbc6bd05b70f0521b`. The follow-up preparation script at `1a956a4` also checks that all component paths are tracked. Its combined preview left the working tree unchanged and its applied version files matched those of the tested RC1 tree. A checkout of the preparation branch alone failed the missing-component check before any edit.

### Initial review follow-up, superseded

On 2026-12-17 UTC, a disposable Linux amd64 checkout combined `04e87e4`, `7c8ba3a`, `866c5ed`, `681472e`, `bf299b6`, `bccc79e`, `3d3b07f` and `46ea7f4` (PRs #23 through #30) over `61ccd6d`. Both numerical order and the sequence #23, #26, #29, #24, #25, #28, #27, #30 produced tree `3786185f0cd27ae807ae427168d4c2f793ccfccd` without manual edits. The qualification record itself was added afterward. This tree is unmerged. Repeat the checks on approved main before signing.

| Check | Result on synthetic inputs |
| --- | --- |
| Rust 1.100.1 | 146 regular tests on Linux amd64, 146 release tests with musl and 23 PostgreSQL 18.7 tests passed. Formatting, Clippy, rustdoc, lint, license, audit and content checks passed |
| Storage | The checksum-verified private v0.1.0-rc.1 executable wrote 80 tokens. The new reader refused version 1 before upgrade. After applying schema and delivery protocol 2, verification matched the old output byte for byte, the old reader and writer refused the store and replay added zero. Two hybrid replicas with matching corrections and contradictory services retained 1,090 tokens under unknown |
| Statements | A 31-day March ledger yielded 66,650,000 nanodollars at synthetic rates, or −19,933,350,000 after subtracting a $20 subscription. An outdated scan withheld the difference until an idle import. A fully priced OpenCode step spanning the upper bound widened the range by 620,000 nanodollars. A changed statement file left authenticated usage available |
| Protocols | The scrape, Alloy to Prometheus, Grafana panel queries and decoded OTLP HTTP and gRPC points matched 2,240 tokens split 1,160 and 1,080 between OpenAI and OpenRouter. The priced portion was $0.0026 with 1,160 unpriced tokens. Replay added zero. Restart recovered 1,080 with zero live, then added 1,080 live. The RC1 state upgrade recovered 1,105 Claude, 37 Codex and 531 Antigravity tokens, then added 1,105 Claude tokens once |
| Quota | A newer HTTP Date refreshed unchanged weekly exhaustion without a database. Three captures added 3, 0 and 3 history rows. At the 4 MiB cap the recorder gauge fell to zero while a new weekly balance of 2% remained visible on the live scrape |
| Browser | Chromium and Firefox matched 33,511 tokens, CLI JSON, +80 live and recovery after 429 and 503. With the debug build both probed a missing forecast route once and locked on 401. Chromium also showed $19.90 net, explicit zero charges and 3.5 sustainable percentage points per hour. Browser password manager prompts were outside automation |
| Distribution | The 16,931,768-byte amd64 and 14,576,080-byte arm64 binaries matched their Docker layers. Both extracted demos gave 32 events and 33,511 tokens. The disposable signer and clean verifier checked the manifest, checksums, SBOMs, provenance and two-platform image and rejected a changed manifest. Local arm64 execution used QEMU 10.2.1 |

The offline Cargo update of the three Tonic packages from main reproduced the candidate lockfile after changing the application version. The resolver selected `windows-sys` 0.52.0 for errno, rustix and tempfile. Neither Linux musl dependency tree contains that package. The offline disk-pressure exercise recovered one +80 with no private marker in the scrape, process output or state. All tests used synthetic data. No trusted signing, deployment or publication was attempted.

A later CI run on the release branch exposed a timing race in the [idle WAL test](../tests/live/opencode.rs). Forcing a writer to close with an active reader reproduced the failure. [SQLite can retain WAL files](https://sqlite.org/wal.html) when the last connection is interrupted. The test now isolates a complete write between polls, then forces a second write with an overlapping reader and closes the writer last. All 24 parallel stress repetitions passed. The rerun including the test change used tree `ef07b195605962117654ca1ce0fb67c2b3dc77dc` with release head `35387db`. All 146 regular, 23 PostgreSQL and 146 musl tests passed. Both packaged executables matched the preceding rehearsal byte for byte.

A subsequent offline `cargo update -p errno -p rustix -p tempfile` restored their `windows-sys` selections to 0.61.2 with no other package changes. The earlier 0.52.0 selection was a resolver choice. Ring still requires the older Windows dependency. Revisit that copy when Ring permits the newer API. Neither Linux musl target contains it.

### Earlier runs, superseded

The next two runs after the initial table below used the same Linux amd64 and emulated arm64 workflow. Each passed 138 regular tests, 22 PostgreSQL tests and 138 musl tests, including replay, both package comparisons, disposable signature verification and rejection of a modified manifest. Both also passed the RC1 upgrade, disk-pressure, Grafana, OTLP and Chromium checks.

| Local tree | Financial head | amd64 bytes | arm64 bytes |
| --- | --- | ---: | ---: |
| `f1c3fb097d1bdd8bc3fc1282b0f3d0fb2dfe870a` | `91f5cfc` | 16,722,872 | 14,394,704 |
| `5bb069c6e788324c8890cdd98ab6646de6967982` | `fbd843c` | 16,784,312 | 14,449,232 |

#### Initial rehearsal

On 2026-12-16 UTC a disposable Linux amd64 checkout combined the proposed history, attribution, quota, operating checks, dashboard, forecast, statement and version changes over `61ccd6d`. The tested feature heads were `75d3317`, `c81544f`, `e1d3cc6`, `6688dd8`, `29edfcf`, `b53aed4`, `d7293f5` and `dda6587`. The local source tree ID was `10b9075897ef79fae19d300cdba353b73ae6f858`. Overlapping edits to the report, quota configuration, command dispatch, examples and documentation were reconciled locally. The owner still needs to review and merge each PR. Repeat qualification on the resulting main revision before tagging.

| Boundary | Synthetic evidence |
| --- | --- |
| Accounting | 137 regular Rust tests on Linux amd64 and again with musl. All 21 separate PostgreSQL 18.7 tests passed. The forecast tests preserve subsecond observation order and isolate expired Antigravity buckets. A priced output-only Claude row retains a partial estimate and withholds the statement difference |
| OpenCode | The raw scrape, Prometheus through Alloy, Grafana panel queries and decoded HTTP and gRPC Collector streams matched 2,240 mixed tokens split into 1,160 OpenAI and 1,080 OpenRouter. Replay added zero. The subsequent +1,080 matched separately. Restart recovered 1,080 with zero live credit, then credited a new 1,080 |
| Browser | Chromium matched the 33,511-token demo against the CLI download. Refresh exposed a new model with 42 tokens without losing the agent selection. The integrated views showed the $19.90 net, explicit $0 charges and a sustainable 3.5 percentage points per hour in separate fixtures |
| RC1 upgrade | A checksum-verified copy of the private v0.1.0-rc.1 archive created a synthetic profile. The proposed binary resumed its state, recovered 1,105 Claude, 37 Codex and 531 Antigravity tokens without live replay, then counted one fresh 1,105. The [offline exercise](../examples/README.md#offline-failure-exercise) also passed |
| Distribution | Rust 1.100.1 produced 16,718,776-byte amd64 and 14,385,744-byte arm64 musl executables. The native and Docker bytes matched on both platforms. The [local signing rehearsal](release.md#offline-v02-rehearsal) checked provenance, inventories, the two-platform index, signature and manifest. Both extracted demos returned 32 events and 33,511 tokens. Local arm64 used QEMU 10.2.1 |

The dependency review found no new stable direct major releases. The Tonic family moved to 0.14.11 with Rust 1.88 minimum and MIT licensing. Axum still pins matchit 0.8.4. Recheck on the next Axum update. The application retains one SQLite binding and no new shipping dependencies.

All inputs were synthetic. No provider login, production update, trusted release signature, tag, registry upload or publication occurred. A disposable key cannot establish the release identity. Follow the [maintainer procedure](release.md#maintainer-procedure) after review and separate authorization.

## Retention lookup

A synthetic in-memory SQLite comparison used one scope with 20,000 queued revisions and a page of 256 eligible events, each with one pending revision. The median of three executions of the candidate query was 261.357 ms with the schema at `36600cb` and 0.154 ms with the additional `(scope, event_id)` index. Both selected the same rows and counts. The [regression](../tests/history/reservations.rs) checks the query plan on a reopened store. The measurement excludes index creation, full ledger verification, writes and disk I/O.

## One synthetic year

At revision `59ceeb0`, each command imported the same 10 GiB file into a fresh store. The three runs overlapped on the VM, so these figures describe operation under contention and cannot rank database engines. PostgreSQL 18.7 used a private Unix socket and default durability. The hybrid writer was disconnected and allowed up to 1,100,000 pending revisions. The default ceiling is lower.

| Observation | SQLite | PostgreSQL | Hybrid local |
| --- | ---: | ---: | ---: |
| Import, seconds | 351.23 | 325.38 | 649.14 |
| Seconds per GiB | 35.12 | 32.54 | 64.91 |
| Import peak process RSS, KiB | 12,452 | 9,384 | 12,848 |
| Repeat import, seconds at 0.01 s resolution | <0.01 | <0.01 | 0.04 |
| Storage bytes per million events, rounded | 1,527,132,813 | 1,709,328,125 | 1,984,640,625 |
| Full-year daily JSON report, three successive runs, seconds | 15.49, 5.92, 6.01 | 4.22, 3.56, 3.48 | 11.52, 5.61, 5.61 |

All three accepted 1,048,576 events. Reopening read zero new rows. Every full-year report returned 365 daily groups and 1,132,462,080 tokens. The hybrid report showed all 1,048,576 pending deliveries. Disk measurements use SQLite file length or PostgreSQL total relation size including indexes for the application's tables. They exclude sources, backups, write-ahead logs and temporary space. RSS excludes server processes. The first read and later reads differ markedly. Use a bounded reporting interval for interactive work.

Recreate the input in a fresh private scratch directory with at least 15 GiB free per isolated run. The following script writes a **10 GiB** file. Adjust the event count for smaller checks.

```python
import datetime
import json
count = 1048576
with open("year.jsonl", "xb") as f:
    for i in range(count):
        day = datetime.date(2025, 1, 1) + datetime.timedelta(days=i*365//count)
        row = dict(timestamp=f"{day}T12:00:00Z", type="assistant", requestId=f"r{i}",
                   message=dict(id=f"m{i}", model="demo", usage=dict(input_tokens=400,
                   cache_read_input_tokens=600, output_tokens=80), content=""))
        line = json.dumps(row, separators=(",", ":")).encode()
        f.write(line[:-3] + b"x" * (10239-len(line)) + line[-3:] + b"\n")
```

Use the [same storage flags](history.md) for each command. Measure `ai-exporter import --claude year.jsonl` twice, then `ai-exporter report --since 2025-01-01 --until 2026-01-01 --daily` three times. Use GNU time with elapsed seconds and peak RSS. Check the actual event and token totals before comparing resource use.

## Backlog and recovery

The final 20,110 records approximate a week by volume. They crossed eight calendar dates. Hybrid ingested them offline in 6.66 seconds. The three local reports took 0.13, 0.12 and 0.11 seconds. Sync delivered and acknowledged 20,110 revisions in 9.37 seconds on a local PostgreSQL socket. The destination reported 21,718,800 tokens. A separate 1,024-event socket trace at `2396169` counted 1,643,530 outbound and 132,425 inbound bytes including protocol setup. This is roughly 1,605 bytes sent per revision. Actual network latency, TLS overhead and bandwidth remain unmeasured.

At 700,000 pending revisions, counting the queue took 29–63 ms per batch. Keeping the remaining capacity under the existing exclusive local writer lock avoids rescanning the whole queue. The cache updates on commit, invalidates after delivery and is rebuilt on restart. A paired append trial started from four independent copies of the completed hybrid database above. Each append added 5,100 new 10 KiB rows. In execution order the results were `82ae107` 5.16 s, `2396169` 2.74 s, `2396169` 2.19 s and `82ae107` 4.69 s. The full-year timings above predate the optimization.

## Live collection during import

With the same build and parallel historical activity, a fresh 3,277-row Claude input at 10 KiB per row took 689 ms to reach reader up at 100 ms polling. A scrape contained 22 sample series. In four idle seconds the process used one 10 ms CPU tick, about 0.25% of one core. Peak RSS was 13,996 KiB. A 4,096-row burst added 327,680 output tokens in 919 ms while a five-worker client pool performed 400 loopback scrapes. Median, p95 and p99 request durations were 1.21, 2.14 and 2.85 ms. This includes client-side overhead. It excludes the collection stack and browser refresh. The [stack checks](../examples/README.md) separately measure sequential backend and Grafana query visibility.

## Privacy and upgrade checks

On the same VM, revision `7c3a77f` passed 33 default tests. The two native mappings test put a marker inside an incoming resource array and untrusted point attributes, then inspected the response, scrape, decoded downstream gRPC batches and SQLite file after termination. Unsupported log and trace paths returned 404. Additional fixtures cover malformed encoding, excessive point and stream counts, hostile labels, overlong rows, copied and truncated files, symlink ancestors, permission errors and a second writer. The report API tested two accounts and rejected attempts to select another account. The [offline check](../examples/offline.py) traced file and network access in a separate namespace and tested a full 1 MiB filesystem. A failed retention transaction preserved 80 tokens until a successful retry. There is no diagnostic bundle or raw-record replay table to inspect.

The older `d1e1ef0` output checkpoint resumed with 50 output and 30 reasoning. The following interval classified 1,080 after establishing the new input baseline. A separate build of `9bee27f` supplied a private TOML profile accepted by doctor and a checkpoint that already included input. The candidate classified 1,080 immediately on that upgrade. The earlier dashboard from `9bee27f` and Collector 0.166.0 passed the classified, reported and unclassified comparisons with synthetic native Claude input. New quota and cost panels were absent in that dashboard. Doctor rejected synthetic live schema 777 without changing its bytes. Historical schema 2 and delivery protocol 0 also failed safely in the [recovery tests](../ci/verify-postgres). Other older combinations remain unqualified.

The two `7c3a77f` Docker archive layers were extracted and run with only a read-only executable, private tmpfs, proc and device mounts under UID and GID 65532 with networking isolated. Arm64 used a static QEMU binary. Both returned 33,511 synthetic tokens. With the monitoring stack the same executables returned 1,105, 1,080 and 1,031 tokens. These tests exercise isolated root filesystems and the packaged bytes. The hosted jobs separately load the archives in Docker and exercise [Compose](../ci/demo-smoke). A Docker daemon and native arm64 hardware were unavailable locally.

## Concurrent first start

The first [hosted full workflow](https://github.com/latent-sre/agent-usage-exporter/actions/runs/48963242781) at `68e65ce` failed during replica synchronization. On PostgreSQL 18.7 a local reproduction with twelve simultaneous writers against a fresh database produced eleven catalog uniqueness errors. Serializing schema creation alone still allowed an index lock to deadlock against a writer. The fix takes a transaction-scoped advisory lock, checks for the schema, and runs initialization only for a new database. The first-start transaction finishes before event processing. Three independent local clusters then accepted all twelve writers. The [database regression](../ci/verify-postgres) checks for one accepted event and eleven suppressed repeats before exercising migrations, version rejection and TLS recovery.

## SQLite reopen under contention

The [next full run](https://github.com/latent-sre/agent-usage-exporter/actions/runs/48963784812) passed PostgreSQL and arm64, including Docker Compose. The amd64 musl test failed on the synthetic demo. A diagnostic build of `59a02fb` reproduced five SQLite busy errors in 300 runs on disk, using five concurrent demo processes restricted to two vCPUs. A tmpfs run had not exposed the issue. Each process had its own fixture and database.

The importer now awaits rollback on an empty pass and waits for the SQLite worker to close before releasing the directory lock. The demo also closes both stores before cleanup. The same 300-run on-disk check passed without retries. The standard integration test retains the import, immediate reopen and delivery sequence.

## Build paths and oversized records

On Linux amd64 with Rust 1.100.1, the [path check](../SECURITY.md#build-path-privacy) rejected the previous local release executables. At `306d13b` it accepted the default release build and the amd64 and arm64 musl packages. The native and Docker bytes matched on both architectures. The cross-built arm64 demo ran under QEMU. Compiled C dependencies can retain paths in debug symbols. Keep debug builds out of distribution.

The [live regression](../tests/live.rs) used synthetic rows larger than two input buffers. Before the change, two content rows marked token collection unhealthy. The revised reader counted the rows without decoding their bodies. An oversized usage event and an unknown event still triggered two errors. A subsequent valid snapshot recovered the reader and contributed exactly 80 tokens.

## Installed CLI checks

On 2026-12-13, one authorized turn per CLI used a synthetic prompt in an empty project on Linux amd64. Each CLI wrote to a fresh private session directory. The exporter watched the empty roots before each turn. The measurement stack ran in a separate network namespace with Alloy 1.22.0, Prometheus 3.17.0, Grafana 13.4.0 and OpenTelemetry Collector 0.167.0. Only aggregate results are recorded here.

| CLI and mode | Source counts | Original run at `fd7573a` |
|---|---|---|
| Claude Code 2.1.346 print mode | Assistant row and final JSON agreed on 2 input, 1,072 cache writes, 0 cache reads and 4 output | All four classes matched at all five destinations |
| Codex 0.177.4 exec | One snapshot with 17,019 input, 5 output, 0 cached and 0 reasoning. CLI completion agreed. Total 17,024 | Watch detected one session and one turn but treated the only snapshot as a baseline. Native OTLP confirmed the counts |
| Antigravity CLI 1.5.30 interactive | One completed model planner step with 78 inclusive output | All five destinations matched. The row also contained input and cache fields. That build exported only output. The [current mapping](metrics.md#implemented-coverage-with-synthetic-fixtures) has separate synthetic evidence |

Separate authenticated HTTP/protobuf receivers tested the native [Claude sums](https://code.claude.com/docs/en/monitoring-usage) and [Codex histograms](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/otel/README.md). The native scrapes matched the token counts independently. Receiver counters showed 3 of 7 Claude points and 160 of 166 Codex points rejected. That build grouped unmapped and invalid points together. Both token features remained healthy. Do not add native and file totals. Provider-native gRPC and Antigravity native OTLP remain unverified.

**Corrected replay at `fef2362`.** The [first Codex response rule](metrics.md#first-codex-response) credited the unmodified file once in an empty history store. Verification returned 17,024 tokens and a second import read zero rows. For live checks, local copies of all three inputs had only their observation timestamps advanced past startup. All five destinations matched all supported classes. Copying both session files and repeating the agy transcript within the same conversation added zero. A separate [synthetic example](../tests/common/codex.rs) added exactly 80 once at each destination.

**Fresh Codex check at `496bdf1`.** A second authorized Codex 0.177.4 exec turn wrote a single snapshot into an empty watched root. The CLI completion and running counts agreed on 15,606 input and 5 output with zero cached and reasoning tokens. The raw scrape, Prometheus, both Grafana stat queries and both decoded Collector streams showed the same breakdown and a separate reported total of 15,611. The independent native receiver matched the inclusive counts and total, with 159 of 165 points rejected across the full metrics batch. Token health stayed up.

An exact copy left one session, one turn, zero recovered tokens and unchanged live counts. It triggered one [`out_of_order` exclusion](metrics.md#reader-health-and-accounting-quality). The copied model context was 1.631 seconds older than the saved token observation. Omitting that context removed the exclusion. Replaying only the header and context reproduced it. The original fresh write had no exclusions. Importing both files into a new history store accepted one event and one repeat, verified 15,611 tokens and read zero rows on the next import.

| First matching observation in seconds | Raw scrape | Prometheus via Alloy | Grafana panel query | OTLP/HTTP | OTLP/gRPC |
|---|---:|---:|---:|---:|---:|
| Claude original | 0.51 | 1.73 | 1.73 | 0.53 | 0.53 |
| Antigravity original | 2.85 | 3.77 | 3.77 | 3.09 | 3.09 |
| Codex corrected replay | 0.68 | 1.63 | 1.63 | 1.11 | 1.11 |
| Codex fresh after fix | 0.30 | 0.83 | 0.83 | 0.83 | 0.83 |

Fresh turn timings start at the source timestamp, which had only whole seconds for agy. Replay timing starts immediately before the file write. These single observations include polling and sequential readback. The Grafana check used the provisioned classified-token panel query and, for the fresh Codex check, the reported-total panel query as well. Each Collector pipeline decoded cumulative monotonic token sums separately. Browser refresh, multi-turn sessions and other versions remain untested in this run.

Keep the native readers. The [reader trials](../trials/parser-comparison/README.md) found a smaller append read for native Claude, inherited totals in the per-file Codex probe and coverage of an agy SQLite format outside the transcript reader. Reconsider Tokscale for that database if needed. This run used no third-party parser on private records.

## Native rejection diagnostics

On Linux amd64 with Rust 1.100.1, separate synthetic OTLP/HTTP batches reproduced the observed rejection counts. Four Claude token points plus three unrelated points gave 1,105 classified tokens, three unmapped and zero invalid points. Six Codex histogram points plus 159 unrelated points gave 1,080 inclusive tokens, 159 unmapped and zero invalid points. Both token health checks stayed up. The raw scrape, Prometheus via Alloy, Grafana datasource queries and independently decoded OTLP/HTTP and gRPC outputs agreed on the reason counts. The [protocol test](../tests/live.rs) exercises a mixed gRPC request, HTTP replay and older and overlapping intervals.

These observations show how unrelated instruments can produce the earlier rejection counts. The original private requests were not retained, so their precise split cannot be inferred retrospectively.

## Passive quota checks

On 2026-12-14, Linux amd64 with Rust 1.100.1, the [synthetic stack](../examples/README.md) matched Antigravity fractions, absolute amounts, disabled state, availability, exhaustion and reset times at the raw scrape, Prometheus, Grafana and separate OTLP HTTP and gRPC Collector outputs. The [process tests](../tests/live/agy_quota.rs) exercise private captures, restart, expiry and stale or malformed input. That run used only invented inputs.

In a separate signed-in check at `d19ed63`, Antigravity CLI 1.5.30 supplied all four [recognized buckets](metrics.md#antigravity-quota) at startup with a temporary status line override. No prompt was sent. Four fractions and three reset times matched at the raw scrape, Prometheus via Alloy, provisioned Grafana queries and independently decoded OTLP/HTTP and gRPC outputs in an isolated stack. The fourth fraction appeared without a reset gauge. This verifies one client and account configuration. Absolute amounts, disabled pools and reset transitions were tested synthetically.

A subsequent synthetic replay exposed a boundary case at `d19ed63`. An elapsed absolute reset rejected the entire capture, blocking a fresh weekly fraction. An explicit zero countdown could also leave a previously usable balance visible. The [regression](../tests/live/agy_quota.rs) now requires both expired balances to disappear, the weekly fraction to remain at 60% and an unchanged countdown repaint to stay expired across restart.

An isolated Antigravity CLI 1.5.30 `agy usage --json` probe with an empty home and networking blocked attempted network connections and exited without a quota payload. This does not establish authenticated behavior or request cost. Use the passive feed until there is a need and separate authorization for active refresh.

A prior installed Claude Code status line check observed one weekly reading through the authenticated scrape and Grafana, followed by expiry with Codex still visible. No five-hour Claude value was available in that check. Multi-window coverage remains synthetic.

## Installed watch

On 2026-12-14, a private Linux amd64 installation of `bc34db5` received four Antigravity fractions and three reset times on interactive startup without a prompt. The authenticated scrape and Prometheus agreed on all 27 Antigravity quota samples. The six provisioned Grafana quota queries matched the expected values. After five minutes without a new observation, availability fell to zero for all four pools. Fractions and reset times disappeared while the historical graph retained earlier values.

During a separate logout on the same boot, the operator user manager stayed stopped for 9 minutes 14 seconds with lingering disabled. Raw Prometheus samples showed 19 consecutive successful scrapes with an unchanged exporter start time. All three reader and token checks stayed healthy and each provider’s scan timestamp advanced on every scrape. Live and recovered token counters, parse errors and accounting discrepancies stayed at their pre-logout values. The authenticated scrape and Grafana health panels passed after login. This tests continuity during an idle interval. It does not establish that a signed-out CLI produces new records.

## Private RC1 release

The [v0.1.0-rc.1 prerelease](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.1.0-rc.1) was published on 2026-12-16 UTC. The [tag build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/49702590813) produced the amd64 and arm64 archives from the same approved commit. The approved revision was `41b9b9190cc7ecbaceb1de1b05eeacc3ba6b8e21`. The unsigned `SHA256SUMS` file has SHA-256 `54ca81a422a3690f44e26b7e897cc696a5adf9ad61efda3c72aebe6564c13846`. Compare the verified `IMAGE` to `ghcr.io/latent-sre/agent-usage-exporter@sha256:44edcf06c824d17c4c495f90cb0735a91e78d0ecf35d51f7076b00b654591b9e`. Follow the [installation checks](release.md#unsigned-private-candidates) and the [signing policy](release.md#install-a-verified-candidate) for the planned v0.3.0 RC1 transition.

The [first upload](https://github.com/latent-sre/agent-usage-exporter/actions/runs/49703677868) stopped at the visibility check. The registry denied anonymous access with HTTP 403 before upload and HTTP 401 afterward. The [recovery fix](https://github.com/latent-sre/agent-usage-exporter/pull/19) accepts only the two observed status and error-code pairs. It preserved the tag, all 12 draft assets and the image. The [successful promotion and consumption checks](https://github.com/latent-sre/agent-usage-exporter/actions/runs/49706173589) verified the published index digest, denied anonymous access and confirmed authenticated pulls. Separate read-only jobs downloaded the release and ran both the native binary and the image on each architecture. All four demos returned 32 events and 33,511 synthetic tokens.

A separate download matched all 12 files assembled from the tag artifacts using Skopeo 1.13.3. Both executable path checks passed. The downloaded amd64 binary ran the isolated [stack exercise](../examples/README.md#restart-recovery) through Alloy. The raw scrape, Prometheus, Grafana queries and decoded OTLP/HTTP and gRPC agreed on 1,105 Claude, 1,117 Codex (37 unclassified) and 531 Antigravity tokens. Restart recovery counted 1,105, 37 and 531 tokens respectively without live replay. A duplicated new Claude request then added 1,105 live tokens once. The exercise used synthetic data and made no production changes.

## RC1 package rehearsal

On 2026-12-15 UTC, the Linux build at `e97a71e` used Rust 1.100.1. All 100 regular tests and 16 disposable PostgreSQL 18.7 tests passed. Cargo Audit, dependency licenses, sources and build path checks passed. Clean native archive extractions on amd64 and emulated arm64 produced 32 events and 33,511 tokens. The compatibility link reported `0.1.0-rc.1`. Each Docker archive contained the tested bytes and notices. Local arm64 used Zig 0.17.1 and QEMU 10.2.1.

The packaged amd64 build passed the [synthetic stack](../examples/README.md) with Prometheus 3.17.0, Grafana 13.4.0, Alloy and Collector 0.167.0. Native Claude and Codex input and interactive and headless Antigravity fixtures matched the scrape, Prometheus, provisioned Grafana queries and decoded OTLP/HTTP and gRPC. Repeating downtime records recovered 1,105 Claude, 37 Codex and 531 Antigravity tokens once with zero live replay. The [service exercise](../examples/systemd/README.md) passed a five-second source outage, one +80, a zero restart baseline and a +20,480 burst.

A temporary Ed25519 key signed the [release manifest](release.md) for these local builds. Verification passed, including an all-platform OCI copy between local layouts with the digest preserved. The signing tests reject a different key or modified manifest. A local rehearsal using simulated GitHub responses verified all 13 assets and the draft, image and prerelease sequence. No release key, real tag, remote registry write or GitHub release was used.

### Earlier v0.2 signing plan, superseded

The [current policy](release.md) defers signing to v0.3. The following measurements describe the earlier policy. On 2026-12-15 UTC, local preparation used both Linux archives from the [verified main build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/49475055149) at `54bea0d` with simulated tag metadata in disposable copies. All 12 unsigned assets passed verification, including the digest of the two-platform OCI index. The [release tests](../packaging/test_prerelease.py) checked unsigned v0.1.0 RC1 and RC2, required signing for v0.2.0 RC1 and RC10, and rejected a damaged unsigned asset before publication. The signed test cases used disposable keys. No tag or release was created.

### RC1 installation and checkpoint upgrade

On 2026-12-15 UTC the Linux build at `52637a1` used Rust 1.100.1. All 121 regular tests, 20 isolated PostgreSQL 18.7 tests and 11 release tests passed. The amd64 musl suite repeated the 121 regular tests. Both local Linux archives passed checksum, build-path, image-layer, SBOM and provenance checks. Clean extractions on amd64 and emulated arm64 each reported 32 events and 33,511 tokens. Local arm64 used Zig 0.14.1 and QEMU 10.2.1.

With a synthetic home on amd64, strace showed [discovery](preview.md#find-and-select-session-directories) opening one JSONL file per agent read-only. It showed no transcript reads, provider settings access or network connections. The [operator tests](../tests/operator.rs) cover missing roots, an empty profile, nonstandard homes, symlink refusal, excluded archives, transcript layout and a changed service environment. In the [read-only mount exercise](../examples/systemd/check.py) the extracted executable discovered 375 synthetic files, previewed and applied a watch, counted a repeated +80 once after a five-second outage, restarted at zero and accepted +20,480 fresh output tokens. Rollback restored the original configuration byte for byte.

The [upgrade exercise](../examples/README.md#restart-recovery) started with the downloaded [main build](https://github.com/latent-sre/agent-usage-exporter/actions/runs/49475055149) at `54bea0d`. The new amd64 executable passed doctor and resumed the same checkpoints. A separate run used the new executable on both sides of the restart. Both recovered 1,105 Claude, 37 Codex and 531 Antigravity tokens once, with zero live replay. A repeated fresh Claude request then added 1,105 live tokens once. The raw scrape, Prometheus 3.17.0, Grafana 13.4.0 queries and decoded OTLP/HTTP and gRPC outputs from Collector 0.167.0 agreed.

The [release tool](../packaging/prerelease.py) verified 12 unsigned assets from those local archives using simulated tag metadata and artifact downloads. A local all-platform OCI copy preserved the recorded digest. Mocked publication tests check that missing registry login prevents draft creation and a digest mismatch blocks publication. The [private RC1 release](#private-rc1-release) subsequently verified both live destinations.

## RC1 accounting review

On 2026-12-15 UTC, synthetic cases against `6b98de7` exposed double credit for incomplete Codex forks, contradictory cache and reasoning breakdowns, an oversized replacement header, truncated import bounds, stale explicit-file appends and stale Antigravity reset times. The prerelease guard test also failed in a scratch checkout with version `0.1.0`. The [guard tests](../packaging/test_prerelease.py) now use a fixed candidate and independently reject stable and development versions.

The [Codex fixtures](../tests/history/codex.rs) check a parent and copied child in both orders. The expected credit is 20, down from 40. The [recovery exercise](../examples/README.md#restart-recovery) checks two inherited observations against the scrape, Prometheus, Grafana and decoded HTTP and gRPC exports. Independent SQLite import windows and offline PostgreSQL replicas now flag contradictory subtotals at a shared total of 80 and preserve the first interval. On the earlier build a 100-token report could silently move one token from cache reads to input and one from output to reasoning.

Review of `c76a5c1` reproduced two further failures. Input-only growth during a flat output count yielded 40 of 60 tokens. An oversized header following an existing baseline allowed 35 inherited tokens. The follow-up tests require 60 and zero respectively, including reordered inputs and a restart mid-row. A second review of `6c8b0eb` exposed the reverse case. At an unchanged output count of 20, starting the next interval at 110 input after a previous end of 120 counts 10 input tokens twice. Both file orders now retain the original 30-token interval and flag the competing one. Starting at 120 or 130 allows both 30-token intervals. The follow-up passed 111 regular Rust tests and 17 disposable PostgreSQL 18.7 tests on Linux amd64 with Rust 1.100.1. These fixtures do not establish the frequency of malformed records in real sessions or retroactively correct existing history. See the [upgrade guidance](history.md#scope-and-corrections).

### Additional Codex review at `4daa074`

All five reported failures reproduced on synthetic inputs. The [history tests](../tests/history/codex.rs) now reject a replay whose input starts outside a reservation, reject ten extra cache reads for five extra inputs, and apply the corresponding reasoning constraint. All six orders of the three flat-output segments recover 60 tokens with shared and independent checkpoints. The reversed shared order previously yielded 50. A richer retry constrains subsequent intervals and existing neighbors. The hybrid check drops a local acknowledgment, retries two receipts, compares the SQLite and PostgreSQL manifests, migrates back to SQLite and checks retained evidence. Further regressions cover an impossible union of two sparse readings, an incorrectly cleared conflict and deletion or retention by the less informed replica. Review of `ee4c907` added two further cases. Merging partial readings must reject 20 input tokens against a reported increase of ten. A conflicting deletion or retention marker must stay pending across retries and leave the receiving ledger verifiable, including when it already reserved a weaker interval. A legacy fixture created by `4daa074` accepted a ten-token interval reporting 20 additional cache reads without an input count. A retention attempt at `1824607` failed when the unchanged guard went through stricter validation. The follow-up rejected the invalid increment during new imports, preserved the baseline for the next valid reading and allowed the legacy record to be suppressed. All 119 regular tests and 20 tests on a disposable PostgreSQL 18.7 cluster passed.

On 2026-12-15 UTC the isolated [stack check](../examples/README.md#restart-recovery) confirmed that two totals after a truncated replacement header produced no usage or quota from the child. The previous build credited 35 and exposed 75% remaining. The raw scrape, Prometheus, Grafana and decoded HTTP and gRPC outputs agreed. The verification used synthetic inputs and a disposable database. See [historical accounting](history.md) for upgrade limits.

## Private v0.1 review

The 2026-12-14 Linux amd64 review after the elapsed reset fix used Rust 1.100.1. All 100 regular tests and 16 disposable PostgreSQL tests passed. The [stack checks](../examples/README.md) exercised native Claude and Codex via Alloy and both Antigravity file formats. Repeating downtime records recovered 1,105 Claude, 37 Codex and 531 interactive Antigravity tokens once, with zero live usage across the scrape, Prometheus, Grafana queries and both Collector outputs. Changing an absolute balance to a fraction removed its old gauge after restart.

The [offline checks](../examples/offline.py) found no provider filesystem access or outbound connections during the demo. Disk pressure and retry yielded one 80-token increment with no synthetic marker in state, diagnostics or scrape. The release executable passed the [build path check](../ci/check-paths). Earlier [scale measurements](#one-synthetic-year) cover the ingestion path. They do not measure status line overhead.

For installation, follow the [quota rollout and rollback checks](preview.md#antigravity-cli-quota). Verify the installed build and retained checkpoints before enabling the hook. The [operational and publication checklist](roadmap.md#6-package-benchmark-and-qualify-upgrades) tracks the remaining gates separately from the isolated tests.

## Antigravity accounting replay

Synthetic JSONL on Linux x86-64 with Rust 1.100.1 produced 531 classified tokens for an interactive step. On restart the same increment during downtime produced 531 recovered and zero live. A separate headless replay produced 1,631 classified and 1,031 reported. The [stack check](../examples/README.md) matched each at the raw scrape, Prometheus, provisioned Grafana query and independent HTTP and gRPC Collector outputs. This extends the [earlier checks](#antigravity-cli-provider-check) without a new signed-in turn.

Keep existing checkpoints. Prior facts retain their original breakdown. Reading a copy with a richer breakdown can flag conflicting evidence and exclude the historical fact. For full retrospective coverage, rebuild in a separate empty history profile from the original inputs. Keep it separate from older replicas. Older binaries may not recognize the new model variants in history, so back up history before upgrading.

## Antigravity CLI provider check

On 2026-12-12, the Linux amd64 build at `306d13b` observed one fresh Antigravity CLI 1.5.29 print-mode turn using a synthetic prompt. The completed planner step and final result agreed on inclusive output. The watched transcript, authenticated scrape, Alloy, Prometheus and provisioned Grafana query all matched that increment. The transcript did not provide the full input breakdown.

A separate isolated process replayed the final JSON result twice. The scrape and decoded cumulative OTLP/HTTP and OTLP/gRPC points matched the reported input, output and total once. These are alternative representations of the same turn. Never sum them. No provider-native OTLP signal, multi-turn recovery or other CLI version was tested.

## OpenCode operating checks

On 2026-12-16 UTC the Linux amd64 release build of `61ccd6d` with Rust 1.100.1 ran on the 10-vCPU VM in an isolated network namespace. The [load exercise](../examples/opencode-load.py) creates a synthetic SQLite WAL database. Run `python3 examples/opencode-load.py target/release/agent-usage-exporter` in a disposable Linux environment. No agent login or existing database is required.

| Test | One warm-cache run |
| --- | --- |
| Start with 4,096 settled rows, about 2 KiB of text each | Reader up and zero live credit after 273 ms |
| Five idle seconds with 50 ms exporter polling and a 500 ms database minimum | ≤1 CPU tick (0.2% of one core resolution at 100 Hz). Linux `rchar` increased by zero bytes for reads such as `read` and `pread`. Memory-mapped access such as SQLite shared memory is outside this count |
| Complete 600 unfinished rows in place, exceeding the 512-row tracking limit | 30,000 output tokens visible in 560 ms from commit |
| Remove and restore the closed database, then append one step | Reader down then up. Output held at 30,000 and advanced to 30,050. Sampled peak RSS 16,128 KiB |

A separate [stack restart](../examples/README.md#restart-recovery) on the same 2026-12-16 UTC build of `61ccd6d` kept the WAL writer open. After a single offline completion the scrape, Prometheus via Alloy, Grafana queries and both decoded OTLP transports showed 1,080 recovered and zero live. The next completion added 1,080 live without changing recovery. This used Grafana 13.4.0, Prometheus 3.17.0, Alloy 1.22.1 and Collector 0.167.0.

The [OpenCode 2.5.1 CLI statistics comparison](../trials/parser-comparison/README.md#opencode-fork-and-provider-trial) used synthetic rows on Linux x86-64. The original load trial used five message columns. The restart trial included sequence and update time. Neither is a full CLI schema. Coverage includes disjoint token classes, service and model labels, inherited copies, in-place completion and downtime. There was no authenticated inference, production change, receipt guarantee or observation of real billing. See [live reader limits](preview.md#opencode-live-input) for settled edits, file replacement and sidecars. These single runs include polling delay and exclude browser refresh.

### Repeat with a live writer

On 2026-12-17 UTC on the same VM, the load and stack tests used a [shared seven-column message fixture](../examples/opencode_fixture.py). The workload spans 32 full pages of 128 messages. Each contains 2,100 bytes of synthetic marker text. The 600 completions exceed the pending limit by 88, preserve IDs and advance the update time. The two [restart exercises](../examples/README.md#restart-recovery) on the optimized Linux amd64 build of `61ccd6d` passed independently. With no intervening write all five destinations saw zero recovered and zero live. With one offline completion they saw 1,080 recovered and zero live, followed by 1,080 fresh.

Both x86-64 musl builds used Rust 1.100.1 and the same isolated test. Each sample must reach healthy with zero live tokens, show exactly 30,000 output after overflow, report unavailable while the writer commits to the temporarily renamed directory, catch up to 30,050 on restoration and reach 30,100 after one more write. Each expected sample has a 15-second timeout. All six runs passed. Timings include polling and are observations, not a throughput guarantee.

| Build, three warm runs | Startup ms | Completion ms | Peak KiB | Idle ticks in 5 s |
| --- | --- | --- | --- | --- |
| `61ccd6d` | 344, 332, 345 | 671, 644, 634 | 13,396, 13,524, 13,384 | 0, 2, 2 |
| Earlier combined tree `ef07b195` | 340, 330, 331 | 634, 641, 642 | 13,648, 13,760, 13,952 | 1, 0, 1 |

Linux read character counts held steady. Median completion differed by 3 ms, within the observed spread. This tests the whole service with both builds. The [standalone parser trial](../trials/parser-comparison/README.md#opencode-live-reader) covers a different workload.

### Verify pending overflow

The earlier timings used a fixed wait before completing the 600 rows. They demonstrate the final counts but cannot establish that the reader first saw every row unfinished. On 2026-12-17 UTC an isolated Linux amd64 test of the optimized reader at `1cae447` waited for a distinct OpenRouter input token inserted after the unfinished rows. That sample proves the ordered scan reached the end before the updates. The sentinel contributed zero output. The 600 completions produced 30,000 output tokens in 938 ms from commit, followed by 30,050 and 30,100 after the outage.

A disposable build delayed the first new scan by two seconds and disabled overflow rescanning. The earlier exercise passed that broken build. With the sentinel the same build timed out waiting for 30,000, as expected.
