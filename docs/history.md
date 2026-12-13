# Private history preview

Use synthetic inputs. The live service and one-shot historical commands share the typed provider adapters, 1 MiB record limit, 512-row passes and file generation guards. They use **separate** checkpoints. Importing a file cannot update live counters. The historical commands do not contact a provider or start a listener.

## Local replay

Run in an empty private directory with the binary on PATH.

```sh
umask 077
mkdir -p sample/child
printf '%s\n' '{"type":"assistant","timestamp":"2026-03-08T06:00:00Z","requestId":"R","message":{"id":"M","model":"demo","usage":{"input_tokens":400,"cache_read_input_tokens":600,"output_tokens":80}}}' > sample/one.jsonl
cp sample/one.jsonl sample/child/copy.jsonl
ai-exporter scan --claude-root sample
ai-exporter import --claude-root sample
ai-exporter import --claude-root sample
ai-exporter report --zone America/Chicago --daily --since 2026-03-08 --until 2026-03-09 --format csv
ai-exporter explain
```

Scan decodes two candidates without opening history. The first import accepts one event and records one repeat. The second reads zero new rows. The report covers the 23-hour spring transition and returns one event with 1,080 tokens. JSON is the default. The CSV uses only dates, fixed names and numeric columns. Date filters use half-open calendar intervals in the selected IANA zone, UTC by default. Undated events appear in all-time reports and are excluded from date-filtered totals. Check the unknown-time count and lifetime source exclusions separately. A token event can represent an aggregate interval. Never read event count as a request count across all sources.

Use the same explicit file switches as [serve](preview.md), or pass multiple `--claude-root` and `--codex-root` arguments for nested projects, active and archived sessions. Only regular `.jsonl` files under the selected directories are eligible for recursion. The walk skips links and limits discovery to 24 levels and 100,000 directory entries. An incomplete final row waits for the next import. Repeat the command after an interruption. A completed transaction includes the checkpoint, typed observations, exclusion counts and any pending deliveries. The initial Codex snapshot establishes a baseline. The [fork mapping](metrics.md#input-coverage) accepts paginated children with an explicit, consistent cutoff. Earlier formats remain ambiguous. The shared session checkpoint handles a rotated copy missing an intermediate total.

If a second file starts earlier, import tracks its increasing snapshots separately until it catches up. For example, 150 → 180 followed by 100 → 150 yields 80 tokens. Another copy ending at 220 adds only 40. The earlier file must use the same cumulative field and compatible timestamps, or both files must be undated. Its first stale snapshot and earlier intervals intersecting reserved usage count as ambiguous. Across independent replicas, intersecting intervals on the same cumulative basis are quarantined. Coverage remains uncertain if the reported basis changes. Previously skipped rows in an existing checkpoint aren't rescanned automatically.

## Scope and corrections

`--history-dir` defaults to `history`. Keep this owner-only directory separate from the service's state. Preserve its key and database together. Unknown payer history is local to `--profile`. Select `--account` only for an explicitly isolated set of sources. Use private opaque aliases for the account, profile, installation, project and task. Never put a provider credential or raw account identifier on the command line. An unbounded account claim applies to the entire selected input. A changed login cannot prove earlier ownership.

When a switch time is known, run one import per account with adjacent `--until` and `--since` bounds. Accept UTC dates or RFC 3339 instants at whole seconds. Import and scan use a half-open interval. A bounded import excludes undated observations and Codex increments that do not have both endpoints inside the interval. A newer identical cumulative snapshot advances the start of the next Codex interval without crediting tokens. Dated snapshots are ordered to nanosecond precision. Older snapshots cannot move that boundary backward. Legacy checkpoints only preserve whole seconds. A stale snapshot with changed fields is counted as ambiguous and leaves the last accepted breakdown intact. Review `outside_window` at import and lifetime ambiguous counts in reports. Use disjoint intervals. Overlapping operator claims in different accounts cannot be reconciled automatically. Reassigning a previously credited event requires reviewing its private explanation, correcting the old scope and replaying the original in the new scope. Retain the original until verification succeeds.

Explain can identify a Claude sidechain from its explicit flag, a qualified Codex fork and interactive or headless agy usage. These workload hints do not establish billing identity. A project and task alias are recorded as private references on first observation. They do not become live labels. A copy with only different or missing project and task aliases counts as a repeat and preserves the first attribution. An output correction from another replica keeps the fleet's original project and task for retention. Existing conflicts still require review.

`explain` samples up to 50 private references from the selection. Keep its output local. Repeated identities with different evidence at equal revision are excluded from totals. The correction command requires operator evidence. No transcript field can request a correction. Inspect the original date, before and after quantities and revision before repeating with `--apply`.

```sh
ai-exporter correct --event "$EVENT" --revision 1 --output 90
ai-exporter correct --event "$EVENT" --revision 1 --output 90 --apply
```

For this example the original time bucket now holds 1,090. A stale revision cannot replace the correction. The output field means the recorded output class, preserving a separate reasoning component if present. A `--delete` revision permanently suppresses the event on replay. Earlier normalized evidence remains in the private revision log. This is logical suppression. It does not securely erase history or backups.

## Shared durability

The [disposable conformance suite](../ci/verify-postgres) starts a temporary private PostgreSQL cluster on a Unix socket, then restarts with a loopback-only TLS listener and disposable credentials. Run it as a non-root user with PostgreSQL server tools on PATH. It runs the opt-in [database tests](../tests/history.rs) without contacting an existing database. The ordinary test suite exercises SQLite without PostgreSQL.

Direct mode takes `--postgres-file` with an owner-only PostgreSQL URL file, `--key-file` with 32 random bytes encoded as 64 hex digits, `--account` and `--installation`. Require a dedicated test database. Use an explicit absolute socket directory in the URL's host query parameter for local tests. TCP requires `sslmode=verify-full`. Imports initialize tables and require schema privileges. Reports use read queries. The scope predicate is application-side isolation for trusted writers. Independent tenants need separate restricted databases and keys. A temporary test CA and a rejected certificate exercise TLS on loopback. Cross-host operation, privileges and rotation still need qualification.

Hybrid adds `--hybrid` and a dedicated local history directory per installation. Share the correlation key and account alias only across replicas of the same account. Keep each installation alias unique and stable. Explicitly select this mode on every command. Import and local reports work offline. Use `sync` with the same options to send normalized revisions in bounded batches of 128 by default. Inspect the local pending count. The default 100,000 pending revisions per scope can be changed with `--max-pending`. Hitting the ceiling rolls back the batch and cursor. Drain the queue or increase the limit before retrying. The limit counts revisions, so also monitor free disk space.

The v1 receipt binds account, installation, sequence and a keyed digest covering the event, revision and normalized payload. A retry after a lost acknowledgment cannot add a second credit. The local queue clears only after remote commit. `report --fleet` queries the shared projection. Local and shared totals overlap. History synchronization is explicit and does not include quota, source files or raw provider identities. Pending data is durable across process restarts. A remote restore can lose previously acknowledged data.

## Compatibility

The [SQLx dependency trial](../trials/compatibility/README.md) informed the SQLite, PostgreSQL and Rustls features. Both drivers run the same SQLx 0.9.1 transactions via the runtime-selected driver. Jiff 1.1.1 supplies calendar conversions and a bundled time zone database for scratch images. The trust data license ships inside the binary and can be read with `ai-exporter trust-data-license`. The [license policy](../deny.toml) restricts additional permissions to the specific PostgreSQL TLS dependencies. These dependency decisions do not assign a project license.

## Recovery commands

Use the same scope and storage options on each invocation. Keep the verification digest private. It binds the selected account's ordered normalized revisions, current projection and reserved intervals. `verify` checks keyed fingerprints, linked pending records, event and revision counts and SQLite's quick check. It cannot infer missing files or identify records that never reached this store. A backup of local history covers **all** accounts in the directory, including anonymous data, local key, pending deliveries and checkpoints. Verification compares the selected scope. An external key file needs its own separate protected backup.

```sh
ai-exporter verify
ai-exporter backup --to saved
ai-exporter restore --history-dir saved --to scratch
ai-exporter verify --history-dir scratch
```

Verification and backup reject an event without its matching revision or with a report timestamp that differs from the authenticated payload, including a missing timestamp on only one side.

Each credited Codex interval must have a matching reservation against overlapping copies. A correction updates the reserved start for the same cumulative field and endpoint. Verification rejects missing active reservations, overlaps and reservations without matching revision evidence. It cannot reconstruct a lost reservation for a deleted or conflicting event that might never have received credit. Keep a verified backup and its digest together.

The [SQLite snapshot](https://sqlite.org/lang_vacuum.html) uses a separate private directory. Restore also requires an empty destination. Discard an interrupted destination after confirming the original is safe. Never run a restored writer against a live destination before comparing newer revisions, receipts and suppression markers. Keep retained sources, keys and the old database until the entire recovery has passed.

For a selected shared account, specify both the local directory and the PostgreSQL connection, key and installation options described above. Stop concurrent writers. `migrate --to postgres` previews the local inventory and `migrate --to sqlite` previews the shared selection. Pass `--apply` only after checking scope, space, backups and compatibility. Migration reads a consistent source snapshot in pages of 256. It preserves normalized revisions, the selected revision and conflict status for each event, and the intervals reserved against overlapping Codex copies. Receipts, pending deliveries and reader checkpoints remain local. When restoring SQLite, use the installation alias that will resume writing. Migration advances its delivery sequence past the last PostgreSQL receipt for that account and installation without lowering an existing local sequence. Keep the previous writer stopped. The destination holds one write transaction until the usage totals and manifest match. A mismatch rolls back the copy. Allow space for that transaction and a longer writer lock on large accounts. Repeating a copy can repair missing revisions or a wrong overlap decision from an earlier migration. There is no automatic cutover.

Migration does not move local source cursors, scanner diagnostics, queues or transport receipts. Drain the original hybrid queue with `sync` even after a successful copy. Keep the original writer stopped when switching. For rollback, reconcile new destination writes before switching back. Reconcile suppression markers before resuming imports from disconnected machines. Full recovery requires evidence that has not expired.

`retention --before 2026-03-09 --project example` counts eligible dated events in the selected scope before UTC midnight. Omitting the project selects the entire scope. `--apply` discards superseded local normalized revisions for those events and preserves a keyed suppression revision. Pending and undated records are held. Hybrid delivery propagates logical suppression, while prior remote evidence and backups require their own retention policy. SQLite can reuse freed pages. The operation does not guarantee physical erasure, release space to the filesystem or prevent first-time imports of previously unseen events.

## Offline estimates

Both `report --prices FILE` and `serve --prices FILE` accept an owner-only [TOML rate table](../examples/prices.toml). The serve config key is `prices`. Opt in per profile. Select one pricing tier by supplying its file. The table uses USD only, a positive numeric version and non-overlapping half-open UTC Unix-second periods per agent and exact model. Enter each rate as an integer number of nanodollars per token. A million tokens at USD 2.50 per million use a rate of 2500. Explicit zero is a known rate.

Unmapped models, absent event times, missing classes and total-only remainders contribute to unpriced tokens. An inclusive class needs its own rate. Historical JSON retains exact integer `estimated_nano_usd` or null when no rate applies. Live estimates are floating-point USD counters and cover only new priced usage. A report with an alternative price file previews the effect of a new rate version without writing revisions. Retain both files to reproduce older estimates. Estimates are separate from charges, payments and credits. The preview has no billing integration.

## Private report endpoint

Run `ai-exporter api --today --token-file report.token` with the appropriate historical storage flags, or choose `--since` and `--until` up to 31 days apart. Set `--zone` and `--prices` as for a CLI report. Use an independent random bearer in an owner-only file. The server listens at `127.0.0.1:9109` by default. The [OpenAPI description](openapi.json) is also available via `ai-exporter openapi`.

The only data route is `GET /api/v1/usage/daily`. It uses the same aggregate JSON as `report --daily`, including usage, price coverage and pending counts. The operator selects one account and interval at startup. A token cannot override them. Query parameters, mutations and unrecognized credentials fail. No event samples are included. Requests have a five-second query deadline, a single query slot and a 512 KiB response ceiling. Use the CLI for larger ranges. A local writer can temporarily prevent a report from acquiring its lock. Keep this loopback endpoint private. It is independent of the live scrape and OTLP listeners.

## Reading an exclusion

`explain` returns a lifetime reconciliation for the selected source checkpoints alongside the report interval. It accounts for each processed row once as accepted, invalid schema, oversized, ambiguous identity or total, outside the account window, initial snapshot, duplicate or superseded, conflicting evidence, or non-usage metadata. Reports also flag uncertain evidence, deletions and unavailable times in the projection. A later conflict can remove a previously accepted row from totals. Never subtract a lifetime diagnostic from a date-filtered total.

Older checkpoints may predate the reason counts. Their unaccounted rows appear as `legacy_rows_without_detail`. Shared replicas receive normalized facts only, so local scanner exclusions need to be reviewed on the originating installation. Coverage describes the selected inputs. Even a clean report cannot prove that all sessions were available.
