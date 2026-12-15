# Storage and recovery

The [private history preview](history.md) documents implemented commands, tests and limitations. The remaining sections describe the target contracts.

All three modes share one reporting contract and one set of accounting tests. Run a single Rust binary. Provider adapters emit observations through a common interface. Keep SQL for the exporter’s own stores in the storage layer. For a database input such as [OpenCode](v0.2.md#opencode), isolate read-only queries in the source reader. The same observations must work with every destination.

## First exporter and later deployment choices

The [first export](telemetry.md) needs only local recovery state for readers and delivery. Persist the minimum safe cursor, baseline and replay evidence together. Treat uncertain intervals after a crash as a gap. The full transaction and reporting design below applies when historical storage is enabled.

Storage and delivery are independent decisions. One machine can keep SQLite local. Trusted writers may connect directly to PostgreSQL. A hybrid installation can deliver a local outbox directly or later use an authenticated HTTPS service. Investigate a checkpoint-only deployment for operators with an existing metrics backend. It would carry no historical reporting or durable accounting promise.

## Data flow

1. Discover approved inputs and resume from the last durable position. Stream complete records with bounded buffers. Wait for an unfinished line to complete.
2. Strip unapproved fields before any queue, database or diagnostic output. Normalize source identity, event time, quantities and uncertainty using the [accounting rules](accounting.md).
3. In one transaction, record accepted events or explicit exclusions, projections and checkpoint changes. Hybrid includes pending deliveries in that commit. A failed commit leaves the source position unchanged.
4. Serve scrapes from a bounded snapshot. Read historical reports through indexed queries. A scrape must never traverse the session directories.
5. Export live metrics independently of historical synchronization. Neither slow remote queries nor a failed telemetry destination should block other outputs.

Use file identity, generation and offset to resume. Handle truncation, rotation, movement into an archive, missing files and format changes explicitly. Recovery may rescan a source because event identity survives a rescan.

## Logical schema

| Records | Contents and purpose |
| --- | --- |
| Accounts, subscriptions, installations | Opaque identity, provider, billing scope, alias and machine association |
| Sessions and relationships | Source, CLI version, workload, optional project alias, parent or fork lineage, start and end |
| Usage events and revisions | Stable identity, event time, normalized quantities, source evidence, version and correction history |
| Quota observations | Bucket, scope, units, window, reset, observed time and freshness |
| Prices, payments and credits | Effective dates, model identifiers, exact amounts and currencies |
| Checkpoints and exclusions | Local source position, parser version, suppression markers and errors by reason |
| Outbox and receipts | Installation, sequence, event identity, revision, delivery status and retry schedule |
| Reporting views and rollups | Rebuildable summaries by time, account, workload, provider and model |

This is a logical model. Physical schema, indexes and retention defaults need benchmarks. Keep raw paths, secrets and transcript content out of shared tables. Local reports must work without network access in SQLite and hybrid modes.

## Durability by mode

**SQLite** uses one local writer with bounded batches and readers for reports. Use a local filesystem and a consistent online backup. Restore into a scratch location and validate before replacement. [SQLite deployment guidance](https://www.sqlite.org/whentouse.html) informs the single-writer design.

**PostgreSQL** accepts direct writes from multiple installations. Use a separate database, scoped writer and migration permissions, verified TLS and restricted read-only reporting views. During outages, pause checkpoints and retry retained inputs. Live-only events may be lost. Report a coverage gap and return a retryable error when durable receipt was promised. No implicit SQLite dependency.

**Hybrid** uses SQLite for local durability and PostgreSQL for shared reports. Local reports include pending work. Fleet reports disclose the last successful sync per machine. Do not sum local and fleet views.

### Delivery contract

Version the batch and receipt format before implementing a second transport. Include installation scope, sequence, schema version, event identity, revision and operation. Bind acknowledgments to the committed scope and sequence. Reject incompatible peers before advancing their cursors. Exercise the same replay, restore and deletion tests for direct and HTTPS synchronization. A successful OTLP export cannot acknowledge a database transaction.

### Hybrid delivery

1. Send bounded batches in installation sequence order. Use a unique event key and revision rule in PostgreSQL. [Atomic upserts](https://www.postgresql.org/docs/17/sql-insert.html) help enforce uniqueness. Establish revision ordering before accepting a replacement.
2. Acknowledge only after the remote commit. If the reply is lost, resend. An identical revision must produce no additional usage. Preserve an explicit conflict for mismatched payloads with equal revision.
3. Use capped retries with jitter and a separate budget per destination. Track backlog size, oldest age, last success, errors and free space. A full queue pauses durable collection before losing pending data. Surface a degraded state and any gaps.
4. Compare retained event revisions by partition after a restore and periodically. Acknowledged events can disappear when PostgreSQL is restored to an earlier snapshot. Rebuild from retained local records, including deletions. Report irrecoverable gaps if source and local history have expired.

### Migration and retention

A migration must offer a preview, snapshot the source, check schema compatibility, copy in resumable batches and compare unique events, revisions, exclusions, time buckets, currency totals and quota observations. Drain or transfer pending work. Switch writers once, after validation. Keep the original store available for rollback and reconcile any writes made after cutover before switching back.

PostgreSQL to SQLite requires an explicit account or installation selection on shared deployments. A local export must stay within the caller's access. Test both directions and both transitions involving hybrid with pending data.

Set separate policies for raw normalized events, summaries, quota snapshots, diagnostics and receipts. Protect pending events against expiry. Deleting a project or account must suppress reimport and propagation from disconnected peers. Reconcile deletion markers before accepting old batches. Document when backups expire and how to reapply deletions after recovery.

**Unverified recovery procedures.** Test process death before commit, after commit, after delivery and before acknowledgment. Include interrupted migrations, a full disk, restored databases and lost local files. No recovery guarantee applies until the corresponding replay and comparison pass.
