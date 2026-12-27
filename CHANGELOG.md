# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [3.0.0] - 2026-12-27

Progressive delivery: a new version goes to a growing share of an environment's instances, each
step held and checked, and stops itself (rolling everyone back, or pausing) when instances reject
it, fail their health check, or go silent after taking it.

### Upgrading from 2.x
- **Database migration 2** adds the `rollouts` and `rollout_events` tables. It runs at start, in
  one transaction, after the automatic `tallyset.db.pre-migration-1-<time>` backup. Existing data
  is untouched (tested on a 2.x database). A 2.x server refuses the migrated database, so keep the
  backup if you may need to go back.
- **Publish, rollback and promote can be refused with `409 rollout_active`** while a rollout is
  open in that environment (the CLI exits 4, as for other conflicts). Let the rollout complete or
  abort it first. Nothing changes for environments without rollouts.
- **SDKs need no change.** During a rollout, the distribution API answers each instance with the
  version meant for it. The SDKs are unchanged from 2.0.0 and follow rollouts and rollbacks as
  they are (tested with real watchers).
- Embedders of the server library: `Settings` has a new field, `rollout_tick` (default 1 s).

### Added
- **Rollouts** ([ADR-008](https://github.com/bloopdex/tallyset/blob/main/docs/adr/008-progressive-delivery.md)):
  steps of percentages (default 5, 25, 50, 100), a hold per step, a failure threshold with
  automatic rollback or pause, a minimum of confirmations, label selectors (`ring=canary`,
  `region=eu`), scheduled starts, pause, resume, advance and abort. Which instances take part is
  deterministic per rollout and instance, and each step only adds instances. The current version
  stays current until the last step completes; ending early publishes the starting content again
  as a new version.
- **Approvals.** In a protected environment, a rollout waits until an approver other than the
  person who started it approves it; resume and advance need an approver. Maintainers can start
  rollouts there.
- `tallyset rollout start|list|status|approve|pause|resume|advance|abort`; `status --wait` exits 0
  when the rollout completes and 1 when it is aborted, rolled back or paused, for pipelines.
- `GET`/`POST …/envs/{env}/rollouts`, `GET …/rollouts/{id}` (with its history),
  `POST …/rollouts/{id}/{approve|pause|resume|advance|abort}`.
- Dashboard: a Rollouts tab with progress, health and actions, and "Roll out gradually" in the
  Publish form.
- Every rollout transition is recorded in an append-only history and the audit log
  (`rollout.created`, `rollout.advanced`, `rollout.rolled_back`, …), with counts, never values.

### Known limitations
- One open rollout per application and environment.
- No Prometheus metrics for rollouts yet; use the API, `rollout status` or the audit log.

## [2.0.0] - 2026-12-27

Safer change: Tallyset now checks a configuration against the schema each running instance was
built for before publishing it, explains what a schema change means, promotes versions between
environments without overwriting environment-specific values, diagnoses itself, and restores
verified backups.

### Upgrading from 1.x
- **Publishing can now be refused with `409 incompatible_consumers`** when running instances
  declared a schema version the document does not satisfy. The response lists the schema versions,
  violations and instance ids. Fix the document, or pass `force` (CLI `--force`); a forced publish
  is audited. Scripts that treat any non-2xx as failure keep working. Scripts that retry on 409
  should retry only on `error.code` `head_moved` (the compare-and-swap conflict); the CLI exits 4
  for both.
- **One process per data directory.** The server takes a lock file, `tallyset.lock`, in the data
  directory; a second server on the same directory exits with an error.
- **Rust 1.89** or later to build from source (was 1.88).
- No database migration. Stored password hashes keep working (tested against hashes written by
  1.x).

### Added
- **Schema compatibility.** Each schema change is classified compatible, review or breaking, with
  an explanation per field, and every environment's current document is checked against it:
  `tallyset schema check [--fail-on review|breaking]` for CI, `POST …/schemas/check`, the impact
  in the response of a schema push, and live in the dashboard while editing a schema.
- **Consumer checks.** Validation and publishing check the document against each schema version
  active instances declared (`config validate -e`, `config publish`); the dashboard shows which
  instances would refuse it and asks for confirmation to force.
- **Promotion.** `tallyset config promote -e production --from staging [--dry-run]`, `GET`/`POST
  …/envs/{env}/promote`, and a Promote tab in the dashboard. Fields marked `x-tallyset-scope:
  environment` keep the target environment's values (an array containing one is kept whole);
  versions record where they came from. A promotion can be pinned to the source version that was
  reviewed (`--from-seq`, `expected_source_seq`); the dashboard always pins it.
- **`tallyset doctor`**: transport, reachability, database, token, versions, clock skew, schema,
  fleet health, and a local data directory (integrity, lock, leftover copies). Exits 1 on failure.
- **Verified backup and restore.** `admin backup` runs a full integrity check on the copy and
  prints what it holds. `tallyset admin restore --from FILE` verifies first, keeps the replaced
  database aside, and rolls back on failure.
- `GET /api/v1/server`: server version, database schema version, server time, the caller.
- The TypeScript SDK loads with `require` as well as `import` (CommonJS applications, Jest), and
  is attached to each release as an npm tarball.
- An example integration in a NestJS service ([docs/examples/nestjs.md](https://github.com/bloopdex/tallyset/blob/main/docs/examples/nestjs.md)),
  from dogfooding.

### Changed
- Dependencies: argon2 0.6, jiff 1, sha2 0.11, tower-http 0.7, getrandom 0.4.
- The automatic backup before a migration is named `tallyset.db.pre-migration-<N>-<time>`, so a
  retried migration keeps both copies.
- CI builds the workspace on the declared minimum Rust version.

### Known limitations
- Compatibility analysis covers a profile of JSON Schema keywords; a change to anything else
  (`$ref`/`$defs`, `allOf`, `anyOf`, `if`/`then`, …) is reported as *review*, never compatible.
  The consumer check is exact whatever keywords are used.
- Progressive rollouts and approvals are planned for 3.0.0.
- One server process and one SQLite database; no single sign-on; no container image yet.

## [1.0.0] - 2026-12-27

The first release: typed runtime configuration with per-instance adoption tracking. Tallyset
validates each configuration against a JSON Schema before anyone can publish it, delivers it to
every running instance, and shows, instance by instance, whether it was delivered, applied and
confirmed healthy, or rejected and why.

### Added
- **Server**
  - Projects, applications, ordered environments (protected ones need the approver role), and
    members with roles viewer, maintainer, approver, owner.
  - JSON Schema 2020-12 schemas with `x-tallyset-secret` (only `secret://` references accepted)
    and `x-tallyset-scope`.
  - Strict JSON, YAML and TOML parsing (duplicate keys refused) into one canonical form with a
    SHA-256 content hash.
  - Immutable versions. Publishing is compare-and-swap (`expected_seq`); a rollback is a new
    version.
  - Diffs between versions and between environments, with secret fields masked.
  - Audit log.
- **Distribution**
  - Consumer registration and long-poll delivery: level-triggered and at-least-once.
  - Adoption reports (`delivered`, `applied`, `confirmed`, `rejected`, `failed`), idempotent,
    monotonic and checked against the content hash.
  - Stale detection; per-instance history.
- **Dashboard**
  - Which instances run which version, which failed to adopt, and why.
  - Publishing with live validation and conflict detection; history with diffs and rollback;
    consumer detail; tokens, users, account and audit.
  - Keyboard accessible, checked against WCAG 2.1 AA; light and dark themes.
- **`tallyset` CLI**
  - `serve`, `admin bootstrap|token|backup`, `login`, and project, app, env, schema, config,
    consumers, status, token, user and audit commands.
  - `--output json` and documented exit codes.
- **SDKs, for Rust and TypeScript (Node.js 20+)**
  - A background watcher that resolves secret references locally (environment and file
    providers, pluggable).
  - A last-known-good cache for offline start.
  - Reverts to the previous configuration when the health check fails.
- **Operations**
  - `/healthz`, `/readyz` and Prometheus `/metrics` (administrators); JSON request logs.
  - Online backup; an automatic backup before every database migration; integrity check at start.
- **Documentation**: an OpenAPI 3.1 description of every endpoint, kept in step with the server
  by a test; operations, CLI, SDK, architecture, security model, testing, release process and
  reproducible benchmarks.

### Security
- Argon2id passwords, computed outside the database lock.
- `__Host-` session cookies with CSRF tokens.
- API and consumer tokens, stored as hashes. A token cannot create a token that outlives it.
- Login throttling per user and address and per address. Failed logins are audited, without
  recording names that are no user.
- Per-address rate limit, a strict Content-Security-Policy, and plain HTTP refused off loopback.
- History tables are append-only, enforced by database triggers.
- No document or secret value in error messages, syntax errors, logs or audit details, enforced
  by tests.

### Known limitations
- One server process and one SQLite database; no clustering or high availability.
- No single sign-on and no multi-factor authentication.
- Progressive rollouts, promotion between environments, compatibility checks and approvals are
  planned for 2.0.0 and 3.0.0 (see the [roadmap](https://github.com/bloopdex/tallyset/blob/main/docs/roadmap.md)).
- The TypeScript SDK is not yet on npm; build it from the release's source.
- No container image yet.

[Unreleased]: https://github.com/bloopdex/tallyset/compare/v3.0.0...HEAD
[3.0.0]: https://github.com/bloopdex/tallyset/compare/v2.0.0...v3.0.0
[2.0.0]: https://github.com/bloopdex/tallyset/compare/v1.0.0...v2.0.0
[1.0.0]: https://github.com/bloopdex/tallyset/releases/tag/v1.0.0
