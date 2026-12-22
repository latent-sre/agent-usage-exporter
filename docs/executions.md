# Agent execution analytics

Use the source build's `executions` command for an offline comparison. It prints aggregate JSON to stdout. It has no ledger writer, service, destination, network client or provider login. Opening the same file again recomputes the same view. Keep the input and output private. Performance depends on workload mix, contention, client behavior and coverage. Never use these measurements to rank people.

## Read a Codex rollout

```sh
agent-usage-exporter executions --codex example.jsonl
```

Select one regular file explicitly. The reader recognizes terminal `event_msg` records with a turn ID. It uses the [Codex turn completion fields](https://github.com/openai/codex/blob/e1362fcd/codex-rs/protocol/src/protocol.rs#L2523-L2554). Both `task_complete` and `turn_complete` are accepted. A non-null error marks failure. A `turn_aborted` marks cancellation. Missing IDs increase `unidentified`. An unterminated final line is ignored and sets `partial_tail` until completed. A malformed complete line fails the report. The scan is bounded to the original file extent, 256 MiB per file and 1 MiB per line.

Only explicit duration and first-token timing from the terminal event are measured. Other activity in the same file cannot establish per-turn retries, version, model or tool costs. A copied parent turn could belong to a different session. This command does not establish ownership or billing.

**Local trial.** Codex CLI 0.179.0 ran one synthetic turn against an isolated loopback response server with no provider login. Its terminal event recorded 330 ms duration and 287 ms to first token. The reader returned those two numbers and one successful run. This verifies the format. The timings include the local stub and cannot establish provider speed.

## Compare explicit samples

In a private directory, save one JSON object per completed logical run. Use a unique opaque ID per agent. Record retries inside that run. The input is capped at 4 MiB and must be an owner-only regular file with no symlinks or hard links.

```sh
umask 077
cat > runs.jsonl <<'JSON'
{"id":"a","agent":"claude","model":"demo","workload":"review","version":"1.2.3","outcome":"success","duration_ms":2000,"first_token_ms":100,"input_tokens":1000,"cached_input_tokens":600,"output_tokens":80,"tool_calls":3,"repeated_tools":1,"retries":1}
{"id":"b","agent":"claude","model":"demo","workload":"review","version":"1.2.3","outcome":"success","duration_ms":1000,"output_tokens":20,"retries":0}
JSON
agent-usage-exporter executions --samples runs.jsonl
```

Expect two runs, duration p50 of 1,000 ms and p95 of 2,000 ms, one first-token sample, one retry and 100 output tokens over three seconds (33.33 tokens/s). The cache fraction is 0.6 from just the first run. Check the sample count beside every comparison.

- Required fields are `id` (1–256 visible ASCII bytes), `agent` (claude, codex, agy, opencode, gemini or local) and `outcome` (success, failed or cancelled). Equal copies count once. Conflicting observations for an identity withhold that entire run. The report counts conflicts by identity.
- Optional grouping fields are `version` (three numeric components), `model` (bounded by the exporter model catalog, others grouped as unknown) and `workload` (coding, review, tests, research or other). Do not compare unknown groups as if they represented one identifiable model.
- Optional unsigned 32-bit fields are `duration_ms`, `first_token_ms`, `first_chunk_ms`, `approval_ms`, `retries`, `tool_calls`, `repeated_tools`, `subagents`, `peak_parallel`, `compactions`, `input_tokens`, `cached_input_tokens`, `output_tokens`, `context_tokens` and `context_limit`. Use inclusive input. A streamed chunk can contain several tokens or metadata. Keep its timing separate from first-token latency. Never supply prompts, commands, tool arguments, repository names or credentials.
- Distributions use nearest-rank percentiles across observed values. Absent samples have null statistics. Zero is observed. A sum of per-run peaks or overlapping durations cannot establish simultaneous demand or elapsed wall time.
- Throughput divides successful output tokens by summed positive run durations including retries. Cache and context fractions divide summed observations by summed positive input and capacity respectively. Only paired observations contribute. Failed and cancelled runs still contribute their known timing and activity.

The report rejects unknown sample fields, inconsistent subsets and more than 20,000 distinct runs or 256 comparison groups. Narrow the selection before retrying. Use the [history report](history.md) for token totals and [session measurements](sessions.md) for versioned context snapshots.
