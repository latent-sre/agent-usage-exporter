# Project and task reports

Use the source build to group credited requests across agents and days. A task is an operator decision. The exporter never infers it from prompts, directories or branch names. Reports use positive numbers for projects and tasks. Unknown assignments stay null. Keep the assignment file, reports and explanations private.

## Group existing usage

During import, pass the same opaque aliases for related inputs in the same ledger scope. Importing a copy under another name cannot reassign it. Preview alternatives with a work map instead.

```sh
umask 077
agent-usage-exporter import --claude example.jsonl --project demo --task build
agent-usage-exporter import --codex run.jsonl --project demo --task build
agent-usage-exporter report --workloads --daily
```

The JSON `work` array groups the entire interval by project and task. `detail` adds date, agent, model, session where known and workload. Use one level at a time. Each level can contain at most 256 groups. Overflow empties that array and sets `work_truncated` or `detail_truncated` independently. The total remains available. Zero unpriced tokens alone cannot prove that all quantities were observed. Check incomplete events and [report coverage](history.md).

In the synthetic test a duplicate Claude request contributes 1,080 once. Two Codex increments add 50 and 30 on the same task. Reassigning the Codex session produces two groups of 1,080 and 80 with unchanged global usage and verification digest.

## Preview a reassignment

Create an owner-only TOML file of at most 64 KiB. Order each list to reserve stable numbers starting at 1, including when a group is absent this week. Use up to 256 unique aliases per list, each 1–32 ASCII letters, digits, underscores or hyphens. Other imported aliases receive numbers after these lists in first-seen order. Without a map all numbers are local to the response.

```toml
projects = ["demo"]
tasks = ["build", "review"]

[sessions.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef]
project = "demo"
task = "review"
```

Replace the invented reference with a private `session` from a local `explain` sample. This is available for identified Codex spans. Where a session is unknown, use `[events.REFERENCE]` with the sampled `event` instead. The sample is limited to 50 entries. Use a narrow reporting interval for discovery. Do not publish references.

```sh
agent-usage-exporter report --workloads --work-map work.toml
agent-usage-exporter api --dashboard --workloads --work-map work.toml \
  --token-file report.token --since 2026-03-02 --until 2026-03-09
```

Use a [dedicated report token](history.md#private-report-endpoint). Under **Workloads**, select a task to see a filtered total. The same filter works for model comparisons. The API exposes numbers and aggregates to every bearer holder in the configured scope. No caller can choose a file or change the scope. Each render reads the map again. Project and task filters clear on refresh.

Event rules take precedence over session rules, then the original attribution applies. Both aliases in a rule must be declared. `work_override_events` counts matched credited events. `work_unmatched` counts unused rules, including rules outside this interval or shadowed by other rules. Compare with the same command without the map. Omit the map to roll back. This never changes ledger identity, corrections, retention, live counters or billing assignments.

## A local weekly report

[weekly.py](../examples/weekly.py) uses Python 3.11+ and the built exporter. It covers the most recent completed Monday through Sunday in the selected time zone. The end date is exclusive. Use `--as-of YYYY-MM-DD` for a reproducible boundary. The Markdown view uses nano-USD estimates where available. Omit `--markdown` for JSON. Use a private directory and schedule the command after imports, for example on Monday morning. This example replaces only the last locally generated report after success.

```sh
set -eu
umask 077
out=$(mktemp ./weekly.XXXXXXXX)
trap 'rm -f "$out"' EXIT
python3 -B examples/weekly.py --binary target/debug/agent-usage-exporter \
  --history-dir history --zone America/Chicago --work-map work.toml --markdown > "$out"
mv "$out" weekly.md
```

The optional `--mcp` mode uses the [Python MCP SDK](https://github.com/modelcontextprotocol/python-sdk) over stdio. Use a dedicated environment. The SDK is optional and does not ship in the Rust binary.

```sh
python3 -m venv .venv
.venv/bin/python -m pip install 'mcp==2.4.0'
.venv/bin/python -B examples/check-weekly.py target/debug/agent-usage-exporter --mcp
```

For a trusted local MCP client, configure that Python interpreter with absolute paths to the script, binary, history and any map, using the weekly command with `--mcp` in place of `--markdown`. Review the JSON first. The client can read the entire configured summary. The server captures one immutable week on startup. Restart it to refresh. It offers `get_usage`, `get_project_usage(project)`, `get_coverage` and `get_costs`. Ask for the snapshot age, last import and coverage before using totals. A missing project, truncated groups or stale imports cannot establish zero usage. The tools cannot open paths, accept SQL, select accounts or request current provider balances.

The check uses a synthetic Chicago week containing the spring clock change. Two included events total 80 tokens after replay. The test also checks out-of-scope requests and unavailable prices. Omit `--mcp` to run just the standard-library checks.
