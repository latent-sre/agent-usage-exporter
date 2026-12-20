# Claude Code session measurements

Use the source build to answer two separate questions. The [status line](https://code.claude.com/docs/en/statusline) describes one running session, its elapsed time and its current context. [Native telemetry](https://code.claude.com/docs/en/monitoring-usage) measures active seconds across the process. Both are opt-in. Neither changes historical token credit.

## Compare versions and workloads

Try this synthetic example in an empty private directory. It uses the same session across an upgrade and supplies the version on every observation.

```sh
umask 077
record_sample() {
    printf '{"session_id":"example","version":"%s","model":{"id":"demo"},"cost":{"total_duration_ms":%s,"total_api_duration_ms":%s},"context_window":{"total_input_tokens":65000,"context_window_size":100000}}\n' "$1" "$2" "$3" |
        agent-usage-exporter claude-session --directory sessions --workload coding
}
record_sample 2.1.90 1000 200
record_sample 2.1.90 41000 2200
record_sample 2.1.346 50000 3000
record_sample 2.1.346 80000 4000
agent-usage-exporter sessions --directory sessions
```

The first reading establishes a baseline. Expect 40,000 ms elapsed and 2,000 ms API wait for 2.1.90, then 30,000 ms and 1,000 ms for 2.1.346. The 9,000 ms between versions stays excluded. Elapsed time includes idle time while the session runs. API wait is a separate cumulative reading. Missing or regressing API time contributes no wait interval. An older elapsed counter fails without changing storage.

Use one private directory per profile. For approved collection, pass the original status line JSON on stdin and select `coding`, `review`, `tests`, `research` or `other` explicitly. A Bash wrapper can forward the same stream to an existing status line. Keep that command and any existing quota capture in place.

```bash
tee -p >("$HOME/.local/bin/agent-usage-exporter" claude-session \
  --directory "$HOME/.local/state/ai-exporter/claude-sessions" --workload review >/dev/null 2>&1) |
  "$HOME/.local/bin/current-status-line"
```

Use a parent directory that already exists. Check the report for fresh observations after setup. Each snapshot must identify the session, a numeric three-part CLI version, a model and cumulative elapsed milliseconds. Identical repeats do not renew freshness. Adjacent readings contribute only with matching version, workload and recognized model. A change and return between snapshots cannot be detected. Compare workloads with similar coverage. Interval counts, elapsed time, API wait and peak context cannot establish causation or productivity.

The helper retains one current record per keyed session and running comparisons in owner-only `sessions.json`. It omits paths, prompts, raw session identifiers and free-form model names. Keep the key and measurements private. Input is limited to 1 MiB and storage to 4 MiB. If the store fills, preserve the original and start a separate directory. Each new directory establishes its own baselines.

## View the busiest context

Use `serve --claude-session-dir sessions --dashboard --scrape-token-file scrape.token` with the [private dashboard setup](dashboard.md). In **Sessions**, compare the latest readings to the CLI. Numbers identify sessions only within that report. The authenticated `GET /api/v1/sessions` accepts no query parameters. The dashboard remains optional.

The full window is the denominator. Current input includes cache reads and writes exactly once. If only the three input components are present, sum them. A contradiction rejects the sample. Output, cumulative billed tokens and a provider's rounded auto-compact percentage cannot replace this calculation. Context can shrink after compaction. Unknown values remain absent. `--session-ttl` defaults to 300 seconds on both commands. On the next discovery pass expired gauges disappear together. A missing or unreadable feed lowers readiness.

For each model the context gauges select the freshest available set of sessions and report the one with the highest fraction used. For example, 65,000 / 100,000 wins over 80,000 / 200,000. Grafana panels 36–39 show 65%, 100,000 capacity, 65,000 used and 35,000 remaining. These gauges carry only agent and bounded model.

## Measure native active seconds

With [native Claude input](preview.md#native-claude-opt-in), select `--native-mapping claude-activity` to accept token usage and monotonic `claude_code.active_time.total` sums in seconds. As with native Claude, this selects the native token writer. Keep the default mapping for token-only collection. Require `session.id` and type `user` or `cli`. The receiver privately keys each stream and accepts fractional seconds. Each credited active-time increment is bounded at 2⁵³ − 1 nanoseconds (about 104 days). Duplicate intervals earn nothing. First cumulative points and resets establish baselines.

Grafana panel 35 shows `ai_active_time_seconds_total` (OTLP `ai_active_time_seconds`, unit `s`) by agent and type. These independent clocks can overlap. The dashboard keeps process-level active seconds separate from version comparisons because the native stream does not establish a matching version and workload for each interval. Stop the relay or restore the previous mapping to roll back. Remove the capture wrapper and session option to stop session measurement.

## Evidence

Run `cargo test --locked --test sessions`, `cargo test --locked --test live active_seconds`, the [browser check](dashboard.md#browser-regression) and the [stack exercise](../examples/README.md) with `--native claude --session-check --alloy`. On Linux amd64, Chromium and Firefox matched the synthetic comparison above. The raw scrape, Prometheus via Alloy, Grafana and decoded OTLP HTTP and gRPC agreed on all four context gauges and on 3.5 user seconds and 60.25 CLI seconds. A concurrent collection test alternates two sessions and an expired set over 1,000 scrapes and OTLP batches. The earlier callbacks could return three of four gauges. Each collection now reads all four from one snapshot or returns none. A 101-snapshot trial kept the same 100 intervals in 647 bytes, compared with 31,476 bytes in an initial append-only prototype. Size depends on session and group counts. Real client versions and other providers require separate evidence.
