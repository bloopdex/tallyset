# ADR-009: Retention of adoption history, bounded by the database

- Status: Accepted (2026-12-27), for v4.0.0. Amends ADR-004's append-only rule for one table.

## Problem
Per-instance data grows with the fleet, not with what people do. Every instance writes three
adoption events per version, and instances with generated names (autoscaling, pods) leave a
consumer row behind each time they are replaced. With 1,000 instances and ten publishes a day,
that is about 11 million events a year, and the consumer list fills with instances that will never
return. Until now the adoption history was append-only with no way out.

## Options
- **Keep everything.** Simple and honest, but the database and the consumer list grow without bound.
- **Let operators delete rows by hand** (SQL on the file). It breaks the append-only guarantee
  silently and leaves no record.
- **A recorded, bounded prune.** An administrator asks the server to prune data older than N days.
  The run is recorded first, in an append-only table, and the database refuses to delete adoption
  history at or after the latest recorded cutoff.

## Decision
The third option.

- **What is pruned:** adoption events older than the cutoff; instances last seen before the
  cutoff with no history after it, together with their per-version state; expired sessions.
- **What is never pruned:** versions, schema versions, rollouts and their events, and the audit
  log. They record decisions, grow at the rate people act, and are what an audit needs. Use
  `tallyset audit --export` to archive the audit log elsewhere.
- **How:** `POST /api/v1/admin/prune {older_than_days, dry_run}` or `tallyset admin prune`
  (administrators). The minimum is 31 days, longer than any rollout hold, so an open rollout does
  not lose the instances it counts. A run inserts a row in `retention_runs` (time, actor, cutoff,
  counts) and then deletes, in one transaction, and is audited as `retention.pruned`.
- **The bound is in the database.** The delete trigger on `adoption_events` aborts unless the row
  is older than the latest cutoff in `retention_runs`, and `retention_runs` is itself
  append-only. A bug in the server, or a mistaken statement, cannot remove recent history. The
  source scan (`tests/immutability.rs`) allows exactly one delete statement on that table, in
  `retention.rs`.
- Pruning is never automatic: operators schedule it (a systemd timer or cron, see operations.md).

## Consequences
+ The database grows with what operators keep, and the consumer list shows instances that exist.
+ The append-only guarantee stays enforced by the database, with one recorded, auditable way out.
- Old per-report trails are gone after a prune; the current state per instance and version stays
  for instances that are still around.
- Someone with write access to the database file can still do anything (as before, see security.md).
