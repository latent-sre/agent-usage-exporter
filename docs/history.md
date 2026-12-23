# Private history preview

Use synthetic inputs. The live service and one-shot historical commands share the typed provider adapters, 1 MiB record limit, 512-row passes and file generation guards. They use **separate** checkpoints. Importing a file cannot update live counters. The historical commands do not contact a provider or start a listener.

## Local replay

Run in an empty private directory with the binary on PATH.

```sh
umask 077
mkdir -p sample/child
printf '%s\n' '{"type":"assistant","timestamp":"2026-03-08T06:00:00Z","requestId":"R","message":{"id":"M","model":"demo","usage":{"input_tokens":400,"cache_read_input_tokens":600,"output_tokens":80}}}' > sample/one.jsonl
cp sample/one.jsonl sample/child/copy.jsonl
agent-usage-exporter scan --claude-root sample
agent-usage-exporter import --claude-root sample
agent-usage-exporter import --claude-root sample
agent-usage-exporter report --zone America/Chicago --daily --since 2026-03-08 --until 2026-03-09 --format csv
agent-usage-exporter explain
```

Scan decodes two candidates without opening history. The first import accepts one event and records one repeat. The second reads zero new rows. The report covers the 23-hour spring transition and returns one event with 1,080 tokens. JSON is the default. The CSV uses only dates, fixed names and numeric columns. Date filters use half-open calendar intervals in the selected IANA zone, UTC by default. Undated events appear in all-time reports and are excluded from date-filtered totals. Check the unknown-time count and lifetime source exclusions separately. A token event can represent an aggregate interval. Never read event count as a request count across all sources.

A report accepts up to 50,000 distinct groups. Each group combines a date (with `--daily`), agent and model. More events for a group already present still count. Narrow the date interval or omit `--daily` if a new group would exceed this limit.

Claude can write several assistant fragments for the same request and message. When both identifiers and all normalized usage fields agree, the ledger counts one event. The latest dated fragment determines its day. The earliest also matters for [statement boundaries and price changes](financial.md). For example, matching fragments at 23:59:59 and 00:00:03 across a month boundary receive one credit on the second day. A monthly comparison cannot assign the whole amount to either month with certainty. A missing date paired with a known date or a difference in the normalized model or quantities remains a conflict.

Use the same explicit file switches as [serve](preview.md), or pass multiple `--claude-root` and `--codex-root` arguments for nested projects, active and archived sessions. Only regular `.jsonl` files under the selected directories are eligible for recursion. The walk skips links and limits discovery to 24 levels and 100,000 directory entries. An incomplete final row waits for the next import. Repeat the command after an interruption. A completed transaction includes the checkpoint, typed observations, exclusion counts and any pending deliveries. The initial Codex snapshot establishes a baseline unless it proves the [first root or thread-spawn response](metrics.md#first-codex-response). The [fork mapping](metrics.md#input-coverage) accepts paginated children with an explicit, consistent cutoff. Earlier formats remain ambiguous. The shared session checkpoint handles a rotated copy missing an intermediate total.

If a second file starts earlier, import tracks its increasing snapshots separately until it catches up. For example, 150 → 180 followed by 100 → 150 yields 80 tokens. Another copy ending at 220 adds only 40. The earlier file must use the same cumulative field and compatible timestamps, or both files must be undated. A rejected join leaves both checkpoints intact. An earlier snapshot without root evidence supplies a baseline. An exact join with a baseline-only tail can still prove usage. A matching interval goes through the usual evidence checks. For example, 80 total tokens with 60 output conflicts with 80 total tokens with 50 output on the same event. That event is excluded pending correction. Copies that split or combine intervals must agree on comparable endpoints and known subtotals. A contradiction across different event boundaries marks coverage partial and preserves the original credits. A wider copy that only partially overlaps reserved usage raises an import conflict and marks source coverage partial. The ledger keeps the original credit because the missing segment's classes and date cannot be inferred safely.

When a recovered prefix ends where an existing interval starts, the [importer](../src/history/intervals.rs) compares the cumulative coordinates available on both sides. For example, a stored 80 → 100 interval starting at 5 output tokens contradicts a recovered 0 → 80 prefix ending at 10 output tokens. Import keeps the original 20-token increment, flags the prefix as conflicting and reports partial coverage. If the prefix arrived first, the reader keeps its accepted baseline and can still advance to 100 from the final snapshot. Coverage remains partial because the intermediate breakdown disagreed.

New Codex reservations also retain cache reads, cache writes and reasoning at each known endpoint, including unchanged subtotals. An omitted endpoint supplies no evidence. Independent import windows and hybrid replicas check ordered intervals on the same basis when they reach the shared ledger, including intervals separated by gaps. For example, if both copies report 80 tokens at the boundary but disagree on whether 20 or 21 were cache reads, the first reservation stands and coverage becomes partial. A matching subtotal alone cannot prove that two intervals are disjoint. Without a reported total, output can stay flat while input advances. For example, input and output pairs (100, 10), (120, 20), (130, 20) and (140, 30) contribute 40 input and 20 output. At a fixed output count the next interval can begin at a higher input count, but a lower one would reuse previously counted input.

A missing parent must cover increases of its children across files, independent time windows and replicas. For example, after total 100, another file showing input 50 → 70 and output 20 → 30 requires a total of at least 130. A return at 120 marks the selection partial. Cache reads constrain input and reasoning constrains output in the same way. These bounds cannot earn credit. The importer retains earlier admissions on a cross-file conflict, so reversing the files can change which partial credit survives. Run [verification](#upgrading-history) on older ledgers before relying on their totals.

SQLite writers retain ordered counter bounds for up to 16 recently used Codex sessions per scope. Alternating between those sessions or adding a new Claude observation can reuse the same evidence. A stable total-only run uses an indexed predecessor. An evicted session is checked against the ledger on its next import. A missing, unreadable or incompatible cache entry also triggers a ledger check. A database read or write failure still stops the transaction.

Changes to reservations and selected events clear the stored cache in the same transaction, including changes by older writers. When adding fresh observations, the writer holds the scope lock and can save unaffected sessions again at commit. A correction, suppression or conflict still forces revalidation. Verification always reads the reservations directly. No peer needs the cache and PostgreSQL keeps its evidence within the writer transaction. The first writable SQLite open creates the optional table and triggers. No manual migration or change to the delivery protocol is required.

A gap in output cannot establish a gap in input. If one file covers input 100 → 120 and output 10 → 20, another covering input 110 → 130 and output 25 → 35 reuses ten input tokens. The ledger keeps the first accepted 30-token interval and marks the other as conflicting. It cannot safely date or split the remaining portion. The check still applies if intervening segments omit input. The [live counting rules](metrics.md#implemented-coverage-with-synthetic-fixtures) explain why counters can constrain an interval without receiving credit.

A recovered segment can use input growth when both output readings are equal and neither reading has a reported total. A copy inside an existing output interval must also fit inside the known input range. For example, an input reservation from 100 to 120 cannot cover a replay starting at 90. Across ordered observations both uncached input and non-reasoning output must remain nondecreasing when known. Five new input tokens cannot account for ten new cache reads.

An otherwise identical replay can fill in missing cumulative endpoints. The ledger keeps the original fingerprinted record and selects the combined evidence under the same event and revision. The replay adds no tokens. It can add one pending delivery so a peer can check its own neighboring intervals. If the new evidence contradicts an existing neighbor, the updated event is excluded pending review. If a later neighbor contradicts an already enriched event, that neighbor is excluded. Repeating a weaker copy cannot erase the stronger evidence. The same check protects an equal interval when a replica sends a deletion or retention marker. If accepting that marker would contradict an established boundary, sync rolls back the batch and leaves the delivery pending. Inspect both histories before retrying. Verification checks the selected evidence against its original records and neighboring reservations. Older verifiers can reject a ledger containing multiple compatible observations at revision one.

Existing ledgers remain readable. Earlier records lack some boundary evidence and existing checkpoints skip previously imported rows. Upgrade all writers together. When an earlier result needs reassessment, replay the original inputs in a separate empty history directory, then compare reports before making corrections. Keep the previous backup for rollback.

For replicas using different fields, the ledger compares the other increasing cumulative fields observed at both endpoints. An overlapping interval or a pair without comparable evidence is quarantined. Disjoint increments on a common field can still contribute. Snapshots exceeding the signed 64-bit range for input, output or combined counts cannot be reserved and are excluded. Replaying an older copy without the extra fields alone does not create a conflict. Previously skipped rows in an existing checkpoint aren't rescanned automatically.

### Reassessing Codex subagents after RC2

RC2 can classify a copied parent header as a session change and withhold subsequent child activity. The newer reader recognizes [the explicit child boundary](metrics.md#first-codex-response). RC2 can also exclude matching Claude fragments that differ only in time. Existing checkpoints do not revisit skipped rows or clear recorded conflicts. Keep the prior ledger and its key and [compare a fresh import](#compare-a-fresh-import).

### Rechecking older Codex ranges

Run `verify` for each selected scope before trusting totals from earlier builds. A message about overlapping Codex counters means the stored evidence contradicts the order of the credited intervals. The verifier checks available reservations without changing them, including sessions that switched between total, output and input as their primary counter. For example, after 50 known output tokens, a later reading of 90 input with 120 total is impossible even if output is now missing. A normal report still shows the stored projection. Preserve the ledger and its keys, replay selected sources in a separate empty directory and compare coverage, assignments, corrections and suppression decisions before any cutover. A fresh import cannot recover missing archives or reproduce operator corrections on its own.

A [sparse reading](metrics.md#implemented-coverage-with-synthetic-fixtures) can also reveal a contradiction across separate import windows. Verification retains the minimum outside each component and checks whether the components can fit together, even if they appeared in different files. This can flag a previously accepted ledger without changing its stored totals. If earlier reports have unexpected counter regressions, compare a separate import from the original files even when verification passes. The verifier cannot restore missing readings.

The new counter checks use the existing schema, delivery protocol and event identities. Old checkpoints supply only the bounds they retained. A later checkpoint can remember additional lower bounds, including the previously observed uncached and non-reasoning portions. Neither a reader upgrade nor an idle scan revisits previously excluded rows. Use matching builds on peers and restore the earlier binary and saved state together for rollback.

## Compare a fresh import

Use [RC3](release.md#public-v02-rc3-download) when an older reader may have skipped usable observations. `verify` checks stored evidence. `recheck-history` also reads the selected originals from the beginning, reconciles copies and verifies the result in private temporary SQLite storage. It opens the original history read-only. Live counters, checkpoints and delivery queues stay unchanged.

Stop writers and preserve a [backup](#recovery-commands). Allow space for a full replay under `TMPDIR`. Use the same paths, account or profile, installation, key, project, task and import bounds as before. The comparison covers the **whole selected scope**. `--since` and `--until` apply only to the input observations, just as for `import`. Different time windows can select different sources even at the same path.

Continue the [local replay example](#local-replay) with the same directory and binary.

```sh
agent-usage-exporter recheck-history --claude-root sample
```

Expect 1,080 tokens on both sides, one credited event, two sources, zero `token_delta` and `saved: false`. Check the inventories even when the totals agree.

- `stored` and `replayed` show the credited tokens, events, coverage, exclusions, corrections, deletions and pending deliveries. `token_delta` is replayed minus stored. A positive value can also reflect a deliberate correction or deletion.
- `events` counts identities present on only one side and matching identities with a changed revision, normalized payload or conflict status. This includes disputed and suppressed entries. Changing interval boundaries can replace one event with two overlapping its former range. Never add the two inventories together.
- `sources` compares keyed input selections. A changed source can indicate a rotated file, a different file boundary, an incomplete or retired scan, or an unresolved step. Matching row counts, positions and tail checks cannot prove the original archive is intact.

When `save_blockers` is empty, add `--to` to keep a **separate copy of this scope only**. The command replays the inputs again, checks the conditions again and verifies the saved copy. Use an empty private directory outside the original. Keep using an explicit `--key-file` if you supplied one. Otherwise the copy includes the local key.

```sh
agent-usage-exporter recheck-history --claude-root sample --to candidate
agent-usage-exporter verify --history-dir candidate
agent-usage-exporter report --daily
agent-usage-exporter report --history-dir candidate --daily
```

| Save blocker | What to check |
| --- | --- |
| `source_selection`, `source_boundary` | Check paths, archives, attribution bounds, scan completion and retirement. A replacement file can have the same name and omit earlier usage. |
| `corrections`, `deletions`, `attribution` | Preserve operator decisions, including retention markers. Check the project and task. A single import cannot reproduce multiple sets of aliases. |
| `snapshot_history` | An earlier OpenCode message changed or disappeared. A current snapshot cannot settle that disagreement. |
| `shared_storage`, `pending_deliveries` | Direct PostgreSQL compares the shared scope. Hybrid compares its local scope. Both support preview only. Keep peer history and receipts together. |

Compare daily totals, coverage and [private assignments](#scope-and-corrections) before choosing which history to use. Partial coverage can remain after recovery. An empty blocker list does not certify completeness. Preserve other scopes separately and keep the old ledger and keys for rollback. If verification fails, preserve the original and follow the [manual comparison procedure](#rechecking-older-codex-ranges). Never delete live checkpoints to repair history.

## Upgrading history

History schema and delivery protocol 2 cover provider and interval evidence. A new store starts at 2. Version 1 readers refuse it on open. Version 2 also refuses older or mixed markers until an explicit upgrade.

1. Stop imports, drain hybrid queues, stop all peers and verify backups with the old binary. Retain the keys and a PostgreSQL snapshot separately.
2. Run `agent-usage-exporter upgrade-history` with the usual storage arguments to preview the **whole database**, including every account. Add `--apply` to advance both markers atomically. No event, digest, receipt or cursor is rewritten.
3. Repeat for every local ledger (including hybrid) and once for the shared database with the direct PostgreSQL options, omitting `--hybrid`. Run `verify` on each scope with v0.2 before restarting peers together.
4. To roll back, stop all peers, preserve new writes for reconciliation and restore the pre-upgrade backups as a set. Flipping version numbers back can expose incompatible payloads. Restoring alone loses later imports.

## OpenCode snapshots

Use a v0.2 build with one [selected local database](preview.md#opencode-live-input) and a separate history directory. For example, run these commands on synthetic data.

```sh
agent-usage-exporter scan --opencode-db usage.db
agent-usage-exporter import --opencode-db usage.db
agent-usage-exporter import --opencode-db usage.db
agent-usage-exporter explain --daily
agent-usage-exporter verify
```

Each invocation reads one [committed snapshot](https://www.sqlite.org/isolation.html) using the [live page size](preview.md#opencode-live-input). This deliberately revisits earlier assistant rows because a message can finish in place without advancing its update time. A long import can delay WAL cleanup. Use a consistent SQLite backup for large busy databases. Changes after the snapshot wait for the next import. Rerun after a failed page. Previously committed pages are safe to repeat.

Scan counts candidates without writing. Import uses the same completion and [fork rules](metrics.md#implemented-coverage-with-synthetic-fixtures) as live collection. The keyed message ID survives a database copy within one scope. The date and account bounds use completion time, rounded down to seconds. Upstream statistics can group by creation time instead. Look for `inherited`, `unfinished`, `invalid` and `outside_window` in the summary. An unchanged replay returns zero accepted events and repeats each eligible row. Lifetime diagnostics count examinations, including repeated exclusions. Use per-run accepted counts or report totals to measure usage. An equal-revision quantity disagreement excludes the event pending [review](#scope-and-corrections). Missing source rows never authorize deletion.

OpenCode 2.5.1 can [restart an existing assistant ID and replace its tokens on step end](https://github.com/anomalyco/opencode/blob/v2.5.1/packages/core/src/session/message-updater.ts#L220-L284). Completion is not an immutability guarantee. The frequency of such rewrites in real sessions is unknown. A single snapshot avoids mixing steps from different commits during one pass.

Private explanations include a bounded route. Custom providers become `unknown`. No price or quota follows from a route. [Upgrade all peers](#upgrading-history) before importing. Live checkpoints are independent. See the [mixed replay test](../examples/README.md#opencode-and-codex).

## Scope and corrections

`--history-dir` defaults to `history`. Keep this owner-only directory separate from the service's state. Preserve its key and database together. Unknown payer history is local to `--profile`. Select `--account` only for an explicitly isolated set of sources. Use private opaque aliases for the account, profile, installation, project and task. Never put a provider credential or raw account identifier on the command line. An unbounded account claim applies to the entire selected input. A changed login cannot prove earlier ownership.

Check for Claude requests with fragments on both sides of a payer change. Keep the whole request in one account. Separate account ledgers cannot deduplicate across that boundary. When a switch time is known, run one import per account with adjacent `--until` and `--since` bounds. Use UTC dates or RFC 3339 instants at whole seconds. Import and scan reject a nonzero fractional bound before opening history. If a switch happened within a second, exclude that second from both accounts and review its events separately. Import and scan use a half-open interval. A bounded import excludes undated observations and Codex increments that do not have both endpoints inside the interval. A newer identical cumulative snapshot advances the start of the next Codex interval without crediting tokens. Dated snapshots are ordered to nanosecond precision. Older snapshots cannot move that boundary backward. Legacy checkpoints only preserve whole seconds. An undated snapshot, including an unchanged repeat, retains the last known ordering time but supplies no date for the next interval. A dated repeat can establish a new boundary. A stale dated model change cannot reprice the next increment. A stale snapshot with changed fields is counted as ambiguous and leaves the last accepted breakdown intact. Review `outside_window` at import and lifetime ambiguous counts in reports. Use disjoint intervals. Overlapping operator claims in different accounts cannot be reconciled automatically. Reassigning a previously credited event requires reviewing its private explanation, correcting the old scope and replaying the original in the new scope. Retain the original until verification succeeds.

Explain can identify a Claude sidechain from its explicit flag, a qualified Codex fork and interactive or headless agy usage. These workload hints do not establish billing identity. A project and task alias are recorded as private references on first observation. They do not become live labels. A copy with only different or missing project and task aliases counts as a repeat and preserves the first attribution. An output correction from another replica keeps the fleet's original project and task for retention. Existing conflicts still require review.

`explain` samples up to 50 private references from the selection. Keep its output local. A bounded selection excludes undated conflicts, deletions and samples. The separate `unknown_time` count covers undated active usage. Source diagnostics in `source_lifetime` and `lifetime_reconciliation` span the entire import history. Repeated identities with different evidence at equal revision are excluded from totals. The correction command requires operator evidence. No transcript field can request a correction. Inspect the original date, before and after quantities and revision before repeating with `--apply`.

```sh
agent-usage-exporter correct --event "$EVENT" --revision 1 --output 90
agent-usage-exporter correct --event "$EVENT" --revision 1 --output 90 --apply
```

For this example the original time bucket now holds 1,090. A stale revision cannot replace the correction. A compatible copy can widen the possible Codex usage interval without replacing a corrected quantity. For OpenCode, distinct creation milliseconds prevent a restarted step from supplying the previous step’s provider. Correcting a quantity keeps the provider when the competing copies agree and reports `unknown` when their routes disagree, regardless of import order. The output field means the recorded output class, preserving a separate reasoning component if present. A `--delete` revision permanently suppresses the event on replay. Earlier normalized evidence remains in the private revision log. This is logical suppression. It does not securely erase history or backups.

See [project and task reports](projects.md) for private grouping, report-only reassignment and weekly summaries.

## Report-time assignments

JSON reports group the same tokens by model, [service](metrics.md#token-consumption), billing method and account. Absent route evidence appears under `by_provider.missing`. For accounts and billing, missing evidence stays unknown. A scoped account is labeled configured. Use a 64-character reference from a private `explain` sample to assign one event in an owner-only TOML file.

~~~toml
[events.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef]
account = "work"
billing = "subscription"
evidence = "observed"
from = 1772323200
until = 1775001600
~~~

Use an opaque 1–32 character account alias with ASCII letters, digits, underscores or hyphens. Select `subscription`, `api`, `credits` or `local` only with independent billing evidence. Files are limited to 64 KiB. [Evidence classes](accounting.md#account-attribution) are operator declarations. Configured is the default. Verified and configured apply to the referenced event across revisions unless restricted to a time range. Observed requires both Unix second bounds. The event timestamp must fall at or after the start and strictly before the end. Inferred evidence and disagreement with the configured account remain unresolved. No mapping changes the storage scope or identity of a request.

Run `report --assignments current.toml --preview-assignments candidate.toml`. The main groups use the current file. The preview gives signed token changes by account and billing method. Check unmatched references, conflicts and outside-interval entries in both the preview and `assignment_issues`. Unmatched includes references outside the selected report. Keep the desired file for future runs. CSV and the API reject both flags. The 50-sample explanation limit still applies.

[Upgrade history](#upgrading-history) before writing provider evidence. A quantity correction retains a keyed reference to the accepted original. Only compatible replays of that observation can update the corrected service. Earlier corrections without this evidence retain their recorded route. Since arbitrary route names are discarded, a later allowlist addition requires replaying originals in a separate store to recover the service.

## Shared durability

The [disposable conformance suite](../ci/verify-postgres) starts a temporary private PostgreSQL cluster on a Unix socket, then restarts with a loopback-only TLS listener and disposable credentials. Run it as a non-root user with PostgreSQL server tools on PATH. It runs the opt-in [database tests](../tests/history.rs) without contacting an existing database. The ordinary test suite exercises SQLite without PostgreSQL.

Direct mode takes `--postgres-file` with an owner-only PostgreSQL URL file, `--key-file` with 32 random bytes encoded as 64 hex digits, `--account` and `--installation`. Require a dedicated test database. Use an explicit absolute socket directory in the URL's host query parameter for local tests. TCP requires `sslmode=verify-full`. Imports initialize tables and require schema privileges. Reports use read queries. The scope predicate is application-side isolation for trusted writers. Independent tenants need separate restricted databases and keys. A temporary test CA and a rejected certificate exercise TLS on loopback. Cross-host operation, privileges and rotation still need qualification.

Hybrid adds `--hybrid` and a dedicated local history directory per installation. Share the correlation key and account alias only across replicas of the same account. Keep each installation alias unique and stable. Explicitly select this mode on every command. Import and local reports work offline. Use `sync` with the same options to send normalized revisions in bounded batches of 128 by default. Inspect the local pending count. The default 100,000 pending revisions per scope can be changed with `--max-pending`. Hitting the ceiling rolls back the batch and cursor. Drain the queue or increase the limit before retrying. The limit counts revisions, so also monitor free disk space.

The delivery receipt binds account, delivery identity, sequence and a keyed digest covering the event, revision and normalized payload. The delivery identity initially derives from the installation. A migration into SQLite generates a new private delivery identity for future receipts, leaving the installation and source identity unchanged. A retry after a lost acknowledgment cannot add a second credit. The local queue clears only after remote commit. A deletion must protect the intervals it carries. If an interval would overwrite another event's credit, the batch rolls back and stays pending. Check the two ledgers and reconcile overlapping observations before retrying. Do not delete queued rows to unblock delivery. `report --fleet` queries the shared projection. Local and shared totals overlap. History synchronization is explicit and does not include quota, source files or raw provider identities. Pending data is durable across process restarts. A remote restore can lose previously acknowledged data.

## Compatibility

The [SQLx dependency trial](../trials/compatibility/README.md) informed the SQLite, PostgreSQL and Rustls features. Both drivers run the same SQLx 0.9.1 transactions via the runtime-selected driver. Jiff 1.1.1 supplies calendar conversions and a bundled time zone database for scratch images. The trust data license ships inside the binary and can be read with `agent-usage-exporter trust-data-license`. The [license policy](../deny.toml) restricts additional permissions to the specific PostgreSQL TLS dependencies.

## Recovery commands

Use the same scope and storage options on each invocation. Keep the verification digest private. It binds the selected account's ordered normalized revisions, current projection and reserved intervals. `verify` checks keyed fingerprints, linked pending records, event and revision counts and SQLite's quick check. It cannot infer missing files or identify records that never reached this store. A backup of local history covers **all** accounts in the directory, including anonymous data, local key, pending deliveries and checkpoints. Verification compares the selected scope. An external key file needs its own separate protected backup.

```sh
agent-usage-exporter verify
agent-usage-exporter backup --to saved
agent-usage-exporter restore --history-dir saved --to scratch
agent-usage-exporter verify --history-dir scratch
```

Verification and backup reject missing revision links, a rolled-back winning revision, a cleared conflict between incompatible payloads at the winning revision and a timestamp that differs from the authenticated payload. Suppression wins over any usage correction. Concurrent deletions select the highest deletion revision with the digest as a deterministic tie-breaker.

Each credited Codex interval must have a matching reservation against overlapping copies. A correction can extend a reservation. It also records earlier intervals still required on other cumulative fields. Verification checks those commitments across all revisions, including competing deletions. A wider reservation for the same event, field and endpoint can satisfy a narrower one. A missing or conflicting reservation blocks verification, backup and migration. Older records may lack these commitments. An upgrade cannot reconstruct evidence already lost. Keep a verified backup and its digest together.

The [SQLite snapshot](https://sqlite.org/lang_vacuum.html) uses a separate private directory. Restore also requires an empty destination. Discard an interrupted destination after confirming the original is safe. Never run a restored writer against a live destination before comparing newer revisions, receipts and suppression markers. Keep retained sources, keys and the old database until the entire recovery has passed.

For a selected shared account, specify both the local directory and the PostgreSQL connection, key and installation options described above. Stop concurrent writers. `migrate --to postgres` previews the local inventory and `migrate --to sqlite` previews the shared selection. Pass `--apply` only after checking scope, space, backups and compatibility. Migration reads a consistent source snapshot in pages of 256. It preserves normalized revisions, the selected revision and conflict status for each event, and the intervals reserved against overlapping Codex copies. Receipts, pending deliveries and reader checkpoints remain local. When restoring SQLite, use the installation alias that will resume writing. The SQLite destination must have no pending deliveries for this scope. An old writer draining late cannot consume the restored writer's receipt numbers. Keep the previous writer stopped. The destination holds one write transaction until the usage totals and manifest match. A mismatch rolls back the copy. Allow space for that transaction and a longer writer lock on large accounts. Repeating a copy can repair missing revisions or a wrong overlap decision from an earlier migration. There is no automatic cutover.

Upgrade both peers together before writing new interval evidence, dated Claude fragments or retention markers. RC2 verification cannot validate merged Claude times. Keep a verified pre-upgrade backup. Older readers can reject the new fields. Migration does not move local source cursors, scanner diagnostics, queues or transport receipts. A successful copy records a destination receipt so that [statement comparisons](financial.md) retain the gap in scanner coverage. Stop imports and drain the original hybrid queue with `sync` **before** taking the migration snapshot whenever possible. A late delivery still needs reconciliation because it was absent from the snapshot. If an earlier build already reused a receipt, keep the affected directory intact and reconcile its pending evidence against a fresh restore before resuming. Keep the original writer stopped when switching. For rollback, reconcile new destination writes before switching back. Reconcile suppression markers before resuming imports from disconnected machines. Full recovery requires evidence that has not expired.

`retention --before 2026-03-09 --project example` counts eligible dated events in the selected scope before UTC midnight. Omitting the project selects the entire scope. `--apply` discards superseded local normalized revisions for those events and preserves a keyed suppression revision. This includes expired usage still present behind a logical deletion, using the original project when filtering. Repeating the operation skips events with only suppression markers left. Pending and undated records are held. Hybrid delivery propagates logical suppression. The peer keeps earlier evidence until a separate retention or migration decision. Applying a migration **from the compacted source** can discard destination revisions older than the first surviving source revision for that event. This requires that the source retain only suppressions for that event and that no existing reservation would be lost. Check the selected source, destination and backups first. A reverse copy that would restore pruned revisions fails. Keep backup retention separate. SQLite can reuse freed pages. The operation does not guarantee physical erasure, release space to the filesystem or prevent first-time imports of previously unseen events.

## Offline estimates

Both `report --prices FILE` and `serve --prices FILE` accept an owner-only [TOML rate table](../examples/prices.toml). The serve config key is `prices`. Opt in per profile. Select one pricing tier by supplying its file. The table uses USD only, a positive numeric version and half-open UTC Unix-second periods per agent, exact model and optional provider. Enter each rate as an integer number of nanodollars per token. A million tokens at USD 2.50 per million use a rate of 2500. Explicit zero is a known rate.

For v0.2 OpenCode rates, set `provider` to a [known route](metrics.md#token-consumption) such as `openai` or `openrouter`. This key is optional for other agents. Rates for different providers may overlap in time. For one agent and model, overlapping rates for the same provider or an overlap between a generic and a provider-specific rate reject the entire table. An unknown or absent route cannot select a provider-specific rate. Use the commented OpenCode block in the [example file](../examples/prices.toml) to try this with the mixed fixture.

Unmapped models, absent event times, missing classes and total-only remainders contribute to unpriced tokens. An inclusive class needs its own rate. Historical JSON retains exact integer `estimated_nano_usd` or null when no rate applies. A [statement comparison](financial.md#statement) that verifies a zero-usage period reports an estimate of 0. The live `ai_estimated_cost_usd` floating-point counter uses the same rate selection for new priced usage, including route-specific OpenCode rates. A report with an alternative price file previews the effect of a new rate version without writing revisions. Retain both files to reproduce older estimates. Estimates are separate from charges, payments and credits.

## Private report endpoint

Run `agent-usage-exporter api --today --token-file report.token` with the appropriate historical storage flags, or choose `--since` and `--until` up to 31 days apart. Set `--zone` and `--prices` as for a CLI report. Use an independent random bearer in an owner-only file. The server listens at `127.0.0.1:9109` by default. The [OpenAPI description](openapi.json) is also available via `agent-usage-exporter openapi`.

`GET /api/v1/usage/daily` uses the same aggregate JSON as `report --daily`, including usage, price coverage and pending counts. The operator selects one account and interval at startup. A token cannot override them. Query parameters, mutations and unrecognized credentials fail. No event samples are included. Requests have a five-second query deadline, a single query slot and a 512 KiB response ceiling. Use the CLI for larger ranges. A local writer can temporarily prevent a report from acquiring its lock. Keep this loopback endpoint private. It is independent of the live scrape and OTLP listeners.

Historical JSON includes `corrected_events` for credited events at revisions above one. `oldest_pending_seconds` measures the age of the oldest queued delivery for this scope, across all event dates. It is null for an empty queue or an invalid timestamp. A local queue alone cannot establish the freshness of other machines.

Enable `--workloads` on this listener or a JSON report to include `detail` groups by day (with daily reports), agent, model, workload and optional project and session numbers. `corrected` counts corrected events in each group. Workload hints come from recorded execution mode or fork evidence. An import's `--project` alias and any Codex session key become response-local numbers. Unknown fields are null. Raw keys and original aliases stay private. More than 256 groups returns an empty array and `detail_truncated: true` while preserving aggregate totals. Narrow the interval to retry. CSV rejects this option.

The optional [embedded dashboard](dashboard.md) serves its public shell at `/`, `/app.js` and `/app.css`. The [live activity endpoint](interfaces.md#read-only-http-api) runs on a separate listener with its own credential.

## Reading an exclusion

`explain` returns a lifetime reconciliation for the selected source checkpoints alongside the report interval. It accounts for each processed row once as accepted, invalid schema, oversized, ambiguous identity or total, outside the account window, initial snapshot, duplicate or superseded, conflicting evidence, or non-usage metadata. Reports also flag uncertain evidence, deletions and unavailable times in the projection. A later conflict can remove a previously accepted row from totals. Never subtract a lifetime diagnostic from a date-filtered total.

Older checkpoints may predate the reason counts. Their unaccounted rows appear as `legacy_rows_without_detail`. Shared replicas receive normalized facts only, so local scanner exclusions need to be reviewed on the originating installation. Coverage describes the selected inputs. Even a clean report cannot prove that all sessions were available.
