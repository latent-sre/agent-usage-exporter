# Local live exporter

The [private v0.2 candidate](release.md) targets Linux and an isolated single-user environment. It reads selected JSONL files, configured watch roots or a selected OpenCode SQLite database. Start with synthetic data. Select private inputs only with permission and after checking access controls. The exporter never searches the home directory by default, logs into a provider or changes provider settings.

## Try one increment

From the repository root with rustup and a C toolchain, build with `cargo build --release --locked` and run `./ci/check-paths target/release/agent-usage-exporter` for [build path privacy](../SECURITY.md#build-path-privacy). Run this in a shell and keep the printed temporary directory for the next step.

```sh
work=$(mktemp -d)
echo "$work"
echo '{"type":"assistant","requestId":"old","message":{"id":"old","model":"demo","usage":{"output_tokens":500}}}' > "$work/session.jsonl"
target/release/agent-usage-exporter discover --claude "$work/session.jsonl"
target/release/agent-usage-exporter serve --state-dir "$work/state" --claude "$work/session.jsonl"
```

In another shell set `work` to that directory. Wait until `ai_collector_up` is 1 and `ai_tokens_total` is 0. Append one new request and wait one poll.

```sh
curl -fsS http://127.0.0.1:9108/metrics
echo '{"type":"assistant","requestId":"new","message":{"id":"new","model":"demo","usage":{"output_tokens":80}}}' >> "$work/session.jsonl"
sleep 2
curl -fsS http://127.0.0.1:9108/metrics
```

Expect `ai_tokens_total{agent="claude",model="demo",type="output"} 80`. Repeating the append should change only operational counters. Stop with Ctrl-C. Run `cargo test --locked` for the [automated replay and wire assertions](../tests/live.rs).

## Find and select session directories

With a [verified Linux binary](release.md#run-the-verified-files) on your PATH, run the following commands as the account that will operate the exporter. The first command is a read-only preview. Run the remaining commands only for inputs you want to collect. This example selects Claude Code and Codex.

```sh
set -eu
agent-usage-exporter discover --defaults
umask 077
mkdir -p "$HOME/.config/ai-exporter"
cd "$HOME/.config/ai-exporter"
agent-usage-exporter init --watch claude --watch codex
agent-usage-exporter doctor
agent-usage-exporter serve --config exporter.toml
```

Use a new private directory for a fresh install. If the config already exists, use [preview and rollback](#preview-and-roll-back-a-passive-integration). The first scan establishes a baseline. Wait for `/readyz` to return 200, then check `/metrics` for `ai_collector_up`, the tracked file count and a fresh increment as in [the synthetic example](#try-one-increment). No provider request is necessary to test the exporter.

| Selection | Standard Linux root | Files the reader would open |
| --- | --- | --- |
| `--watch claude` | `$HOME/.claude/projects` or `$CLAUDE_CONFIG_DIR/projects` | Nested JSONL, including subagents |
| `--watch codex` | `$HOME/.codex/sessions` or `$CODEX_HOME/sessions` | Nested JSONL in active sessions. Archives stay separate |
| `--watch agy` | `$HOME/.gemini/antigravity-cli/brain` | Only `<conversation>/.system_generated/logs/transcript.jsonl` |

Discovery checks directory entries and opens matching files read-only to check access. It reads no transcript contents, prints no personal paths or identifiers and writes no state. It does not check for an installed executable, verify a login or enable quota. The [Claude override](https://code.claude.com/docs/en/env-vars) and [Codex home](https://developers.openai.com/codex/config-advanced/) come from the setup process environment. Use absolute paths. Invalid overrides block selection instead of falling back to another profile. The private config stores the chosen absolute roots. Changing the environment later leaves the saved selection alone.

| Status | What to do |
| --- | --- |
| `found` | Review the file count and access pattern. Content and token coverage are checked only during collection |
| `empty` | The root can be selected now. Check for a new matching session after the next turn |
| `missing` | Check the selected profile and directory mounts. For a directory that will appear later, use an [explicit root](#follow-new-sessions) |
| `unavailable` | Check absolute paths, symlinks, permissions and [scan limits](#follow-new-sessions) as the service user |

The discovery report includes absent agents and can succeed even with no matches. Use `doctor` to require access to the configured sources. For containers, mount only the chosen session directories read-only and give the exporter its own private writable config and state directories. Set `HOME` to the synthetic home inside the container or use explicit roots. The [image test](../ci/demo-smoke) demonstrates these mounts with synthetic inputs.

## OpenCode live input

Use the v0.2 candidate on Linux. The [OpenCode compatibility trial](../trials/parser-comparison/README.md#opencode-settlement-and-price-coverage) used synthetic records in databases created by CLI versions 2.5.1 and 2.6.3. To try the [disposable Grafana example](../examples/README.md#opencode-and-codex), no personal database or login is needed.

For an authorized local installation, locate the database with [`opencode debug paths db`](https://opencode.ai/docs/cli/). Keep the result private. In a new private directory, provide the selected absolute filename as `OPENCODE_FILE` and run the following with the v0.2 candidate executable on PATH.

```sh
umask 077
agent-usage-exporter init --opencode-db "${OPENCODE_FILE:?select the database first}"
agent-usage-exporter doctor
agent-usage-exporter serve --config exporter.toml
```

For an existing private profile, put `opencode_db = "usage.db"` above the first TOML section and replace the example filename. Relative names use the configuration directory. For a one-off run use `serve --opencode-db FILE`. Discovery never selects a database. Keep state separate from OpenCode. Remove this setting before rolling back to v0.1 RC1.

| Check | Meaning |
| --- | --- |
| `opencode database status=supported` | The required session tables and columns are present. Check token health after the first completion |
| `unsupported-schema` | The expected message or session layout is missing. Check the CLI version and selected file |
| `unavailable` | Check access to the database and any SQLite sidecars. Retry after a writer transition. Never delete sidecars to clear an error |

Use a trusted local filesystem with stable names and no symlinks. Give the reader access to the database and its active [write-ahead log and shared memory files](https://www.sqlite.org/wal.html#read_only_databases). An isolated copy of the main file can miss commits. With no sidecars the reader assumes a clean snapshot and checks the file identity, size, change time and sidecar presence again before applying a page. A change discards the page and triggers a retry. Avoid concurrent file restores or filesystems with unreliable change times. The SQL projection returns only accounting fields. The database itself may contain private conversations.

Wait for `ai_collector_up{agent="opencode"} 1`. Existing settled messages establish the baseline. A new completed message should increase [live tokens](metrics.md#token-consumption) once. A restart with the same path, device and inode can recover unseen completions from the last committed scan start up to process startup. They appear only in the [recovery counters](metrics.md#restart-recovery). A replacement starts a new baseline.

The reader checks for changes at most twice per second between scans. It pages through 128 new assistant rows at a time, revisits up to 512 unfinished rows on changes and rescans after overflow or a changed tail ID. A completion earlier than creation, even by one millisecond, counts as invalid and stays eligible for an in-place repair. Equal timestamps are valid. The reader assumes new rows append and settled usage stays final. It can miss in-place revisions of settled messages, backdated inserts and edits to previously rejected rows until a rescan. A conflicting replay increments discrepancies without revising live totals. Use [history snapshots](history.md#opencode-snapshots) for late completions and revision review. The database supplies no quota or payer evidence.

## Configuration and coverage

Run `agent-usage-exporter serve --help`. The listener is IPv4 loopback only. Use one private state directory per profile on a trusted local filesystem. The process creates the final directory, requires mode 0700 and takes an exclusive lock. Keep its parent private. Local users who can reach the scrape port can read the metrics. Do not share the host network namespace with untrusted users.

| Option | Coverage |
| --- | --- |
| `--claude FILE` | Repeatable. Assistant usage needs a request ID and message ID. The first complete observation wins across selected files. Conflicting revisions increment discrepancies without changing live counters. Use [separate history](history.md) for corrections |
| `--codex FILE` | One session with `session_meta.payload.id`, optional `turn_context` model and running `token_count` snapshots. The first total sets a baseline unless the [first response is proven](metrics.md#first-codex-response). Reject regressions, conflicting session IDs and unresolved forks. Use the [token counting rules](metrics.md#token-consumption) for input, output, reasoning, reported and unclassified usage |
| `--agy FILE --conversation ALIAS` | One interactive transcript. Use the same local alias for copies and a different one per conversation. Count completed MODEL PLANNER_RESPONSE steps by index. See [input, cache and inclusive output](metrics.md#implemented-coverage-with-synthetic-fixtures). No database reading yet |
| `--agy-headless FILE` | Alternative to interactive agy. Read [JSON or streaming JSON](https://antigravity.google/docs/cli/headless/) results with one fresh conversation per invocation. Skip intermediate steps. A changed result for the same conversation is ambiguous. Do not mix representations of a conversation across profiles |
| `--port 9108 --poll-ms 1000` | Default scrape port and polling interval. Up to 32 individually selected files. No parent traversal or symlinks. A failed check sets the agent down while other files continue. Parse failures and ambiguous identities have separate counters |
| `--otlp-http 4318`, `--otlp-grpc 4317` | Optional local collectors. Use independent destinations. HTTP uses binary protobuf at /v1/metrics. Default export interval 5000 ms, adjustable with `--export-ms`. See [delivery behavior](#delivery-behavior) for retry and capacity limits |

The [metrics catalog](metrics.md) defines units and labels. The [token coverage table](metrics.md#token-consumption) describes the implemented counters. Reader health, exclusions and push acknowledgments are also available. See [adapter allowlist](../src/provider.rs) for model aliases. The [activity and quota contract](metrics.md#quotas) covers all three providers. Automatic account attribution remains open.

## Private configuration and diagnostics

```sh
agent-usage-exporter init --config exporter.toml --claude session.jsonl
agent-usage-exporter config-schema
agent-usage-exporter doctor --config exporter.toml
agent-usage-exporter serve --config exporter.toml
```

`init` creates a new owner-only TOML file and refuses to overwrite an existing one. Edit the file in a private directory. Use either `--config` or individual serve flags. Relative paths resolve from the config directory. The 64 KiB config limit, owner-only permissions, strict keys, version, timeouts and port checks apply before opening state. The JSON Schema describes field types and ranges. Use doctor to check cross-field constraints, file access and the existing live schema read-only. An incompatible or unrecovered database needs operator review before a version change.

```toml
version = 1
state_dir = "state"
port = 9108
poll_ms = 1000
# scrape_token_file = "scrape.token"
# otlp_http = 4318
# otlp_grpc = 4317
# export_ms = 5000
# queue_points = 1024
# receive_http = 14318
# receive_grpc = 14317
# receiver_token_file = "receiver.token"

[sources]
claude = ["session.jsonl"]
```

`doctor` performs a read-only source and state permission check and probes configured loopback destinations over TCP. Only delivery metrics verify a collector acknowledgment. `/healthz` checks HTTP liveness and `/readyz` returns 503 while a selected file is unavailable or behind, or a configured quota snapshot is missing or invalid. A readable snapshot with an expired balance remains healthy. Both endpoints omit source details. Set `scrape_token_file` or `--scrape-token-file` for Bearer authentication on `/metrics`. Configure Alloy with a matching `bearer_token_file`. Apply the receiver token file rules below and use separate credentials. The [stack test](../examples/README.md) creates disposable credentials for every run.

## Follow new sessions

To follow a provider as it creates sessions, replace its individual file selection with one root. Use `--claude-root`, `--codex-root`, `--agy-root` or the following TOML table. Choose only the providers you need. Keep archives outside the selected directories.

```toml
[watch]
claude_root = "/private/claude/projects"
codex_root = "/private/codex/sessions"
agy_root = "/private/antigravity-cli/brain"
```

Claude and Codex scan nested `.jsonl` files. Antigravity reads only `<conversation>/.system_generated/logs/transcript.jsonl` and keys step IDs by conversation. Symlinks are skipped. Each root allows 4,096 files, 100,000 entries and 24 directory levels. Discovery runs at the polling interval with a one-second minimum. An empty readable root is healthy. A failed discovery marks that provider down and retries with its previous file set. Check the tracked file count as well as readiness.

The first scan of existing files establishes a baseline and can read substantial history. Later scans use checkpoints. A newly discovered file may already contain a complete turn. A missing root on the first scan establishes an empty baseline. An incomplete or inaccessible initial scan waits for a successful baseline. Watched inputs require a source timestamp strictly after the scan began and no more than 60 seconds ahead. Fractional timestamps can establish activity within the startup second. Undated rows and whole-second ties remain excluded. Replacement files and restarts establish a new baseline. Counters show activity since launch. Use the [restart counters](#restart-recovery) to inspect eligible downtime increments.

## Activity and quota

Set `forecast_dir = "trend"` alongside a quota input to [record private observations](forecast.md). When set, the scrape credential, including any copy held by Alloy, also grants [forecast access](../SECURITY.md#trust-boundaries). Leave recording off if this audience is too broad.

For a Codex file or sessions root belonging to one known profile, set `codex_quota = true` or pass `--codex-quota`. This opts into the local account scope. The exporter reads passive snapshots only. Omit the setting when multiple accounts share the input. `quota_ttl` defaults to 300 seconds. Stale observations retain their timestamp and availability flag while their ratio and exhaustion state disappear. No provider commands run.

Use the [activity and capability metrics](metrics.md#agent-activity-versions-and-capabilities) to distinguish observed support from configuration. A malformed quota can fail a quota check while verified token collection continues. A zero activity count with an up reader indicates no recorded starts or completions since baseline. It says nothing about how many agents remain open.

### Claude Code quota

This optional input works alongside a Claude file, watch root or native token receiver. It uses the [Claude Code status line](https://code.claude.com/docs/en/statusline) without provider requests or credentials. Use one local subscription and a dedicated directory outside the state, history and session directories. Do not combine accounts. The helper and exporter run as the same OS user.

1. Add `claude_quota_dir = "quota"` at the top level of the private TOML, before any tables. The directory resolves beside the config. Alternatively, pass `--claude-quota-dir` to `serve`.
2. Test with a synthetic observation from the config directory. The helper creates the last directory component with mode 0700. Use a separate test profile for this example.

```sh
reset=$(( $(date +%s) + 3600 ))
printf '{"rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":%s}}}\n' "$reset" |
  agent-usage-exporter claude-quota --directory quota
agent-usage-exporter doctor --config exporter.toml
agent-usage-exporter serve --config exporter.toml
```

3. Check the Grafana **Local quota remaining** panel for 76.5% or scrape `ai_quota_remaining_ratio{agent="claude",bucket="five_hour",scope="local",window="five_hour"} 0.765`. See [window freshness](metrics.md#quotas). Before a snapshot exists, doctor reports the missing input and serve continues collecting tokens.
4. For actual use, feed the helper the original status line JSON on stdin, never in arguments, logs or a temporary file. It prints nothing on success. If you already have a status line, keep its existing command and split the input in a wrapper. For example, with Bash, GNU tee and executables in trusted locations, adapt these paths to your installation.

```bash
#!/usr/bin/env bash
tee -p >("$HOME/.local/bin/agent-usage-exporter" claude-quota --directory "$HOME/.config/ai-exporter/quota" >/dev/null 2>&1) |
  "$HOME/.local/bin/current-status-line"
```

Only select the wrapper as the Claude Code status line command if you control that setting. The exporter changes no provider files. The helper reads up to 1 MiB and atomically replaces a private 0600 `claude-quota.json` containing only the two optional percentages, resets and local observation times. Missing windows leave previous observations alone. Invalid input or a busy directory fails the helper without replacing the snapshot. The daemon reads at most 1 KiB per discovery pass. A malformed file needs removal or repair before capture can resume.

To disable, restore the previous status line command, remove the exporter setting and restart the exporter. Remove the dedicated snapshot when retiring or switching accounts.

### Antigravity CLI quota

To see quota without making additional provider requests, select one Antigravity token source and opt in to the [status line feed](https://antigravity.google/docs/cli/statusline/). Use one trusted account per profile and a separate directory from Claude quota and exporter state. The exporter never runs `agy usage` or changes CLI settings. Only the interactive CLI supplies this feed, even when the token source is a headless result.

Try the following in an empty private test directory with the release binary on PATH. This uses synthetic data.

```sh
umask 077
touch transcript.jsonl
printf '{"quota":{"gemini-weekly":{"remaining_fraction":0.35,"reset_in_seconds":3600}}}\n' |
  agent-usage-exporter agy-quota --directory agy-quota
agent-usage-exporter serve --agy transcript.jsonl --conversation demo --agy-quota-dir agy-quota
```

Expect `ai_quota_remaining_ratio{agent="agy",bucket="gemini-weekly",scope="local",window="weekly"} 0.35` and 35% in **Local quota remaining**. See [bucket and expiry rules](metrics.md#antigravity-quota). Do not point a live profile at the test directory.

For an existing installation, add `agy_quota_dir = "agy-quota"` before any tables in the exporter TOML. This resolves beside the config file. For a config under `~/.config/ai-exporter`, a matching Antigravity settings fragment follows. Adapt the absolute binary location and use only if you control this setting. Keep other settings intact.

```json
{
  "statusLine": {
    "type": "command",
    "command": "\"$HOME/.local/bin/agent-usage-exporter\" agy-quota --directory \"$HOME/.config/ai-exporter/agy-quota\"",
    "stack_with_default": true
  }
}
```

`stack_with_default` preserves the built-in line. If you already use a custom renderer, keep it and split its stdin as in the [Claude wrapper](#claude-code-quota), substituting `agy-quota` and the dedicated directory. Keep the raw JSON out of arguments, files and logs. Capture is silent on success. The helper reads up to 1 MiB, writing only normalized values, reset times and local observation times to an atomic 0600 `agy-quota.json` in a 0700 directory. Both processes need the same OS user. A sandboxed service needs read access to that directory.

Verify the new binary supports `agy-quota` before enabling the hook and profile key. Keep existing checkpoints. Restart the exporter after configuration.

1. Before the first supported payload, `doctor` reports the missing snapshot and token collection continues. Malformed input or a busy directory fails capture without replacing the last good file.
2. Open the interactive CLI. The [tested version](qualification.md#passive-quota-checks) supplied readings on startup without a prompt. Check `doctor`, quota feature health and `ai_quota_available{agent="agy"}` separately. A readable feed can have expired balances.
3. Compare each fresh fraction on the authenticated scrape and in Grafana. A missing reset time leaves the corresponding reset gauge absent. After expiry, confirm that the fraction disappears while reader and token health stay up. Check that a restart did not replay history as live usage.

For rollback, restore the previous status line and remove the profile key before starting an older binary. Retire only the dedicated Antigravity snapshot. Use a new directory when switching accounts.

## Delivery behavior

Each destination has a separate in-memory queue. `--queue-points` defaults to 1,024 numeric or histogram points per destination including the batch in flight. The supported range is 64 to 65,536. Increase older settings below 64 before upgrading. During normal collection a snapshot that cannot fit is discarded as a whole. Compare `ai_exporter_snapshot_points` with capacity under load. A `snapshot_too_large` drop needs more capacity or fewer series. A `queue_full` drop can clear as the destination catches up. Monitor `ai_exporter_queue_size`, `ai_exporter_queue_capacity`, `ai_exporter_export_retries_total` and `ai_exporter_metrics_dropped_total` separately for HTTP and gRPC.

Each attempt times out after two seconds. Transient failures get up to two more attempts at the same snapshot with exponential backoff and jitter. HTTP 429, 502, 503 and 504 can specify Retry-After in seconds or HTTP date format. Retryable gRPC failures honor `google.rpc.RetryInfo`. A gRPC `RESOURCE_EXHAUSTED` response needs this signal to be retried. Each retry delay is capped at 60 seconds. A longer server hint ends retries for that snapshot to avoid sending early. The receiver may already have accepted a timed-out request. An exhausted ambiguous delivery has drop reason `unknown`. Partial acknowledgments count accepted and rejected points independently and end retries. Subsequent cumulative exports cover prior counter increments within this process. A process restart loses any undelivered snapshots.

On SIGTERM or Ctrl-C the exporter stops the listeners and asks the SDK for a final cumulative snapshot. If the queue is full, the destinations share a two-second window to obtain space within their point limits. A snapshot larger than its entire queue fails immediately. Delivery and acknowledgment can take longer than this wait for space. Check the exit status. `Final export failed.` means at least one destination did not confirm the full final snapshot. Keep the original files for [historical reconciliation](history.md). There is no durable OTLP queue.

## Native Gemini CLI opt-in

Use the [Gemini CLI setup and counting rules](gemini.md) for a separate metrics-only profile.

## Native Claude opt-in

For total point rejections, query `sum without (reason) (ai_exporter_metrics_rejected_total{source="otlp"})` within a single scrape target. Older builds included unrelated instruments under `invalid`. The [two reasons](metrics.md#exporter-and-transport-health) now distinguish these cases. A nonzero `unmapped` count can accompany healthy token collection. Check the selected mapping before changing the sender. A rejected mapped point can degrade token health. Both reasons still contribute to OTLP partial success. No incoming metric names or attribute values are added to diagnostics.

Select `--receive-http PORT`, `--receive-grpc PORT` or both, with `--receiver-token-file FILE`. Use distinct loopback ports for every listener and destination. The file must be owned by the process user with no group or other access. Supply a random 32–128 character printable ASCII token via protected runtime configuration. The sender must use Bearer authorization. A collector-only deployment can omit all file sources. Use [the synthetic example](../examples/README.md) to test without credentials or a provider login.

This selects native telemetry as the **only live Claude writer** until shutdown. If also selected, Claude files continue to advance private checkpoints and reader health. A healthy file check cannot establish native availability. Watch received, rejected and duplicate point counters. There is no automatic fallback.

The [Claude counter mapping](https://code.claude.com/docs/en/monitoring-usage) accepts uncompressed monotonic `claude_code.token.usage` sums in `tokens` with a recognized token type, a session ID and nonnegative integral values. It needs valid start and end times. First cumulative points and resets establish zero-credit baselines, including a cumulative point whose nonzero start equals its end. A later point with the same start must continue that baseline. A lower sum is rejected and the previous baseline stays in effect. Native token mappings accept nonnegative signed 64-bit integers or integral doubles below 2⁵³. Each credited token increment is limited to 4,294,967,295 after baseline subtraction. A delta must begin after startup. Exact repeats of the latest interval are acknowledged once per stream. Overlapping, reordered or unsupported points get partial rejection. A gap between accepted intervals increments `ai_otlp_interval_gaps_total`. The next delta covers only its own interval. Session, model, type, query source and effort identify a private stream. Keep a single producer per such combination. Multiple processes sharing a session or additional independent dimensions may collide. No request-level claims apply.

Use `--native-mapping codex` to select Codex instead. This keeps Claude files active. The [Codex mapping](metrics.md#token-consumption) reads histogram sums with no declared unit. An empty cumulative histogram with an explicit zero sum establishes a baseline, so the first 80-token observation adds 80. A missing sum cannot establish that baseline. Empty delta histograms remain unsupported.

Within a cumulative series, the bounds must stay fixed and neither the total count nor any bucket count may decrease. The sum can rise only when the count rises. Histograms with just a count and sum remain supported. A conflicting point contributes nothing and leaves the last accepted baseline intact. Check the [native health and rejection counters](metrics.md#reader-health-and-accounting-quality) before interpreting a flat graph. Keep only one producer per receiver. Different processes can emit identical attributes. The exporter can suppress a retry or reject overlap but cannot distinguish those processes reliably.

For a separately instrumented client, choose `genai-claude`, `genai-codex` or `genai-agy` explicitly. This is an operator assertion about the sole producer. The agent label never comes from the sender. The mapping accepts the five development inference usage counters only. Include the same model, operation and provider attributes on successive points. Incoming dimensions outside the allowlist do not separate streams. Use dedicated listeners in separate profiles for independent producers.

The HTTP receiver and exporter accept the protobuf media type regardless of casing and parameters. The receiver requires an uncompressed protobuf body. A busy gRPC receiver returns `RESOURCE_EXHAUSTED` with a 100 ms retry hint. This distinguishes [temporary overload](https://opentelemetry.io/docs/specs/otlp/#retryable-response-codes) from an oversized message.

The receivers limit messages to 256 KiB, process up to 512 points per request, restrict each point to 32 attributes and cap private stream state at 1,024 keys until restart. Neither traces nor logs are accepted. Both transports share one mapping and one in-memory replay cache. Agy native OTLP support remains unconfirmed. No receiver or outbound collector is enabled by default.

## Recovery boundaries

The reader examines at most 512 rows and 1 MiB plus one lookahead byte per source per pass. It buffers up to 16 KiB of read-ahead for the current pass. While catching up it yields between passes. Idle sources still use the configured polling interval. It waits for a newline and skips oversized rows through the next newline. For oversized Codex rows, the reader examines at most 512 bytes of the prefix to recognize response items and item-completed events. Those count as processed non-usage rows. Oversized token events and unrecognized prefixes still count as errors. If a newline-terminated Codex envelope is unreadable, an oversized header appears or the first 512 bytes of an oversized record cannot rule out a session change, the previous session loses ownership. Further rows in that generation may be excluded. Inspect the source locally and confirm the next file generation has a valid header. The reader never interprets the skipped content as usage. SQLite commits the cursor, provider context and keyed BLAKE3 replay evidence together before any live credit. No raw source lines, identifiers or paths are stored. Running totals also have a session checkpoint so that a rotated Codex file missing an intermediate snapshot cannot lower its baseline. The streams table is added on first open. An older build will not maintain it. Back up private state with collection stopped before changing versions. Identity storage grows with the number of distinct records. Protect the database and its local key together.

If the first checkpoint write for a replacement fails, the reader remembers where that file ended on first open. The collector reports down while writes fail. An unchanged device, inode and keyed guard let the same process retry from the original boundary. Rows already started there stay in the baseline. A fresh complete append can then count once, after commit. Another replacement, a changed guard, truncation below that boundary or a restart before commit can require a fresh baseline. No uncommitted boundary survives process exit.

On upgrade, existing two-field Codex checkpoints still supply output and reasoning. Newly tracked fields need a baseline before their first increment. A missing field interrupts that field’s deltas. Its previous maximum survives restarts to reject stale observations. A copied Claude request with additional previously untracked fields can register a discrepancy against an old fingerprint without receiving fresh credit. Restore the pre-upgrade state backup if rolling back, as older readers cannot decode all newer checkpoint shapes.

For individually selected files, all bytes present on first open, restart, detected truncation or rotation form a baseline, including any row already started. This prevents import spikes and can miss activity across gaps. A keyed 256-byte cursor guard detects many same-inode replacements. Arbitrary in-place edits with an unchanged guard are outside the append-only contract. Timestamped records must fall strictly after startup and at most 60 seconds ahead. Within the startup second the reader compares fractional timestamps. A whole-second tie cannot establish new activity. A Codex token snapshot over that future limit also leaves the session checkpoint unchanged. If a previous build saved a checkpoint beyond the limit, the next valid snapshot becomes a new baseline. A valid turn context can select the current model before that snapshot arrives. Usage across that gap is unknown. Undated, previously unseen historical rows appended to individually selected files cannot be distinguished from live usage. Keep imports separate. An unseen series may be absent until the first observation. Counters reset with the process. A crash between commit and delivery can lose an increment. Acknowledgment proves only receiver acceptance.

## Build evidence

The direct dependency versions matched crates.io stable releases on 2026-12-12. The [lockfile](../Cargo.lock) uses MIT or Apache-2.0 compatible direct dependencies. Axum 0.8.9 pins matchit 0.8.4 exactly. Revisit on the next Axum upgrade. The two [trial graphs](../trials/compatibility/README.md) remain separate. The SDK's standard exporter in the trial returns success after logging partial rejection. The live push reader uses [official SDK conversion](https://docs.rs/opentelemetry-proto/0.33.1/opentelemetry_proto/) and generated messages directly so the [acknowledgment rules](https://opentelemetry.io/docs/specs/otlp/) can drive sent, rejected and error counts without logging receiver text.


## Build a minimal image

From the repository root, build the [native package](../CONTRIBUTING.md#verification-and-private-delivery) on Linux amd64. The Dockerfile expands the same archive as the native install, including its license notices and compatibility link. Use a fresh context and Docker BuildKit.

```sh
./ci/package-linux
context=$(mktemp -d)
cp Dockerfile .dockerignore target/delivery/amd64/ai-exporter-linux-amd64.tar.gz "$context/"
docker build --network=none --platform linux/amd64 -t agent-usage-exporter:dev "$context"
docker run --rm --network none --read-only agent-usage-exporter:dev --version
```

The [image](../Dockerfile) uses a numeric unprivileged user and a static binary. Use a dedicated read-only source mount and a separate private writable state directory owned by the selected UID. A neighboring collector must share the same isolated network namespace for loopback access. Publishing a port alone will not reach it. The container has no CLI tools, shell or provider credentials. See [packaging constraints](decisions.md) before testing. CI tests the packaged archives on native Linux amd64 and arm64 runners.

## Restart recovery

On restart, the file reader checks the same path, device, inode, offset and keyed cursor guard. A complete, previously unseen usage record between the committed offset and the file size at reopening can contribute to the [recovery counters](metrics.md#restart-recovery) after the cursor and identity commit. The row's source time must be at or after the saved read time and before this source started. The interval covers unread appends including the last polling gap. Clock skew, delayed writes and imprecise timestamps can leave rows outside it.

The first scan, a replacement file and a legacy cursor without a saved read time each need a completed baseline before recovery is possible. A partial line completed after reopening stays outside recovery. Duplicate suppression applies across files and restarts. New files and detected replacements wait for available resumed inputs to catch up, even when a file changes between batches. This prevents a replacement copy from claiming the original request before recovery. An unreadable original, an unrecognized rotation or data lost before collection can still leave gaps. Keep a separate state directory for each writer configuration. Native OTLP writers do not recover from file copies.

Recovery metrics reset with the process. A crash after the cursor commits but before metric delivery can still lose the observation. For historical reconciliation keep the original files and use a [separate ledger](history.md).

## Service and upgrade checks

For continuous file collection with a home directory available at boot, follow the [watch service guide](../examples/systemd/README.md). It starts only the exporter as the unprivileged source owner and reuses its checkpoint directory. The [isolated check](../examples/systemd/check.py) exercises a source outage, process restart, replay and resource measurements.

The [user unit](../examples/systemd/ai-exporter-user.service) expects a binary under `~/.local/bin` and private TOML under `~/.config/ai-exporter`. Select only the necessary read-only files. The [system unit](../examples/systemd/ai-exporter.service) uses a dedicated service account with no home access. It suits loopback OTLP reception. The system config and token files must be owned by the service user with mode 0600. Set `state_dir = "/var/lib/ai-exporter"` in that config. For either unit, protect the scrape port, disable core dumps and check `doctor` as the intended user first.

Start with a [two-version rehearsal](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback) using synthetic files. For a private upgrade, compare `REVISION` and verify the checksums in the [artifact directory](../CONTRIBUTING.md#verification-and-private-delivery). Test the new binary with a copy of the configuration and synthetic inputs in an isolated environment. Stop the old process before copying its whole private state directory. Keep the old executable and its matching state, key and configuration together. Start only one writer on a given state directory. Recheck readiness, fresh increments and both destinations. Roll back the complete saved set if any check fails. A restored live checkpoint establishes a fresh baseline. Review offline history for any missed interval. Do not restore a disconnected replica without reconciling outstanding revisions and deletions.

## Preview and roll back a passive integration

Run `agent-usage-exporter init` in a private directory and prepare an explicit synthetic source. The following commands select an input in the exporter's configuration only. Provider settings, managed policy, sign-in files and status lines stay untouched.

```sh
agent-usage-exporter configure claude --source session.jsonl --dry-run
agent-usage-exporter configure claude --source session.jsonl --apply
agent-usage-exporter doctor
agent-usage-exporter configure claude --rollback --apply
```

To add a standard session directory instead of a file, substitute `configure claude --watch` for `configure claude --source session.jsonl` in the preview and apply steps. Select `codex` or `agy` the same way. The directory must be readable. An existing root or individual file selection for that provider blocks adding a root.

Source paths are relative to the config directory. Claude appends one selection, Codex replaces the selected file and interactive agy also needs `--conversation`. A native writer for the same provider blocks passive selection. Preview is the default. Application rewrites the typed TOML, which reformats it and removes comments. Keep the private `.rollback` file for one pending change. It preserves the exact original bytes. Rollback refuses to replace any subsequent edit. To keep a verified change, archive the rollback file privately before another change. Restart the service to pick up new settings.

Trace and log processing stay disabled. The only exposed OTLP service is MetricsService. There is no receiver, persistence or forwarding path for either signal. A future opt-in implementation would require independent enablement and credentials, an allowlist for typed measurements with content excluded before queuing, coverage and rejection counters per signal, and a privacy replay against both transports. A metrics mapping cannot authorize either signal.

## OpenCode Go quota

OpenCode's [Go usage endpoint](https://opencode.ai/docs/console/go/#usage) reports three separate meters for one subscription. The exporter makes **no request**. An operator who already obtains a fresh successful response can pipe its JSON directly to `agent-usage-exporter opencode-quota --directory go --observed-at "$response_date"`. Keep the requesting tool, access key and provider response outside exporter configuration and logs. Check the request status before capture. Never pipe an authentication file. Use one ordered feed per private directory.

Pass `--observed-at` with the original HTTP Date header or a trusted RFC 3339 observation time. A newer time refreshes unchanged readings. Future and older times are refused. The helper rejects undated input. Never substitute a replay time. A failed meter leaves its prior reading to expire while valid siblings update. Check the exit status.

Use `serve --opencode-quota-dir go` alone or set `opencode_quota_dir = "go"` at the top of a profile. The database is optional. To try a synthetic feed on Linux, start in an empty private directory. The service prints its loopback scrape URL. Stop it with Ctrl+C.

```sh
set -eu
umask 077
(set -C; printf 'version = 1\nport = 0\nopencode_quota_dir = "go"\n' > exporter.toml)
observed=$(date -u +%FT%TZ)
reset=$(date -u -d '+1 hour' +%FT%TZ)
printf '{"usage":{"rolling":{"status":"ok","percent":30,"resetsAt":"%s"},"weekly":{"status":"rate-limited","percent":100,"resetsAt":"%s"},"monthly":{"status":"ok","percent":50,"resetsAt":"%s"}}}\n' "$reset" "$reset" "$reset" |
  agent-usage-exporter opencode-quota --directory go --observed-at "$observed"
agent-usage-exporter doctor
agent-usage-exporter serve --config exporter.toml
```

The [quota gauges](metrics.md#opencode-go) should show 70%, 0% and 50% remaining. The [stack exercise](../examples/README.md#opencode-and-codex) uses this shape. Authentication, account entitlement and actual reset transitions remain untested. A ChatGPT sign-in has different limits. Go can also fall back to a separate balance, so an exhausted window cannot establish that a request failed. To roll back, remove the quota setting and stop the feed. Retire its dedicated directory when changing accounts.

### Qualifying OpenCode account evidence

**Unverified with a signed-in account.** Keep each test private. Use only separately authorized observations from one account, workspace and plan. Avoid generating requests to exhaust a plan or toggling paid fallback. Record only the CLI version, mode, window and aggregate pass or gap counts. Never attach a session database, request body, credential reference or unredacted response.

1. **Usage.** Compare before and after a single settled interval with no concurrent work. Wait for completion and keep both creation and completion inside the same period. Compare `opencode stats --standalone --year YEAR --models --cost --json` deltas against all five [disjoint counters](metrics.md#token-consumption). The [paired trial](../trials/parser-comparison/README.md#opencode-settlement-and-price-coverage) shows why an open step can make the totals differ. Check [historical replay](history.md#opencode-snapshots) separately. A repeat import should add zero.
2. **Capacity.** Compare each fresh [Go meter](metrics.md#opencode-go) with its matching Console window. Verify the observation time, reset and remaining fraction independently. Check expiry and a naturally observed renewal. A missing reading, failed capture or rejected entitlement leaves coverage unverified. A ChatGPT sign-in does not qualify this feed.
3. **Billing.** If an independent [Console inference receipt](https://opencode.ai/docs/console/api/inference/#cost) is already available, check its final usage field locally. `opencode.billing_source` distinguishes `go`, `go-plus`, `balance`, `free` and `byok`. A balance charge alone can be an ordinary paid request. Confirm the same Go route, exhausted window, [Use balance setting](https://opencode.ai/docs/console/go/#usage-beyond-limits) and a matching settled charge before calling it fallback. The response may precede settlement. Leave the result unknown without that correlation. The exporter does not ingest these receipts or infer payment from a zero cost, a credential reference or a quota drop.
