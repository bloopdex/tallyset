# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [4.0.1] - 2026-12-27

A security patch, from a review of the released 4.0.0 code. Nothing critical or high was found.

### Upgrading from 4.0.0
- No migration; no change to the API, the CLI or the SDKs. Replace the binary or the image.
- **A request must be answered within 90 seconds**, its body included; otherwise the server answers
  `408 request_timeout` and closes the connection. Long polls (at most 60 s) are unaffected.
- **An IPv6 client is rate limited as its /64**, not as one address. Clients sharing a /64 now share
  the request limit and the login limits, as clients behind one IPv4 NAT already did.
- Embedders of the server library: `Settings` has a new field, `request_deadline`; use
  `..Settings::default()`.

### Security
- A client could hold a connection open indefinitely by sending its request body one byte at a
  time; only headers had a time limit. A request, body included, now has 90 seconds.
- An IPv6 client could use a new source address for every request and so escape the request limit
  and both login limits (unlimited password guessing). IPv6 addresses now count per /64.
- `--trusted-proxy` did not match a proxy seen as an IPv4-mapped address (`::ffff:10.0.0.2`) by a
  dual-stack listener (`--listen [::]:8470`), so every client behind it shared one login limit.
- On Unix a backup was briefly readable by other local users: `VACUUM INTO` created it with the
  umask's permissions before it was restricted to the owner. It is now created 0600 before any byte
  is written.
- The CLI's warning about plain HTTP to a remote server was skipped for addresses such as
  `http://127.0.0.1@example.com`; the host is now parsed.
- Releases now carry signed build provenance for the archives, the SDK tarball and the container
  image (`gh attestation verify <file> -R bloopdex/tallyset`).

### Documentation
- `docs/security.md` corrects three claims: the instance limit bounds live instances, not the rows a
  stolen consumer token can add; consumer tokens are not revoked with the API token or the person
  that created them; a restore checks a backup's integrity, not who wrote it. It also states that
  the number of connections is not limited, with the reverse-proxy settings that limit it.
- A [maintenance policy](https://github.com/bloopdex/tallyset/blob/main/docs/maintenance.md):
  supported releases, patch-release criteria, compatibility, platforms, dependency updates, and a
  checklist.
- Private project names were removed from the Phase 0 documents and ADRs; their reasoning is
  unchanged. ADR-001 is now `docs/adr/001-runtime-and-build-time-boundary.md`.

### Testing
- `tests/connections.rs` runs the production connection loop against idle, slow and stalled
  clients, many idle connections, a long poll and a trusted proxy.
- `scripts/release-smoke.sh` and the `verify-release` workflow check a published release on Linux,
  macOS and Windows from its public downloads.

## [4.0.0] - 2026-12-27

Hardening:
- an independent security review of the whole server, with its findings fixed;
- fuzzing and hostile-input tests of every parser;
- upgrades tested from every earlier release;
- retention and audit export for long-running servers;
- a container image;
- every dashboard page checked for accessibility in both color schemes;
- a written API stability policy.

### Upgrading from 3.x
- **Database migration 3** adds the `retention_runs` table and a `parent_id` column to tokens. It
  also allows adoption history to be deleted, but only before the cutoff of a recorded retention
  run. The migration runs at start, in one transaction, after the automatic
  `tallyset.db.pre-migration-2-<time>` backup. Existing data is untouched; CI tests upgrades from
  the 1.0.0, 2.0.0 and 3.0.0 binaries. A 3.x server refuses the migrated database, so keep the
  backup if you may need to go back.
- **Consumer tokens for a protected environment** are now minted and revoked by approvers and
  owners only; maintainers get 403. Tokens already issued keep working.
- **At most 10,000 live instances per application environment** by default. Registering another
  answers `409 instance_limit`; instances already known re-register as usual. Raise the limit with
  `serve --max-instances N`.
- **Labels and `app_version` with control characters are refused** (`422`). Report reasons have
  their control characters removed, except line breaks and tabs. Environment and application names
  are checked like project names.
- **Revoking an API token also revokes the tokens made with it**, and the tokens those made.
  - An administrator's password reset revokes that user's API tokens as well as their sessions.
  - So does `admin bootstrap` on an existing user.
  - Changing your own password still keeps your tokens.
- **Connections**: each request's headers must arrive within 30 seconds, and a keep-alive
  connection idle that long is closed, with or without TLS. Clients reconnect as usual; the SDKs
  and long polls are not affected.
- **Behind a reverse proxy**, pass `--trusted-proxy <proxy address>` and have the proxy set
  `X-Forwarded-For`. Rate limits and login limits then apply to each client rather than to
  everyone at once ([operations](https://github.com/bloopdex/tallyset/blob/main/docs/operations.md#behind-a-reverse-proxy)).
- **SDKs need no change.**
- Embedders of the server library: `Settings` has two new fields, `trusted_proxies` and
  `max_instances`. `serve_tls` is replaced by `serve_connections` (plain HTTP or TLS).

### Added
- **Retention** ([ADR-009](https://github.com/bloopdex/tallyset/blob/main/docs/adr/009-retention.md)):
  `tallyset admin prune --older-than-days N [--dry-run]` and `POST /api/v1/admin/prune` remove
  per-instance adoption history older than N days (at least 31), and instances gone since then.
  Versions, schemas, rollouts and the audit log are never pruned. Each run is recorded and audited.
- **Audit export**: `tallyset audit --export [--after ID]` writes JSON Lines, oldest first, so you
  can ship the audit log to another system incrementally. Both audit endpoints accept `?after=ID`.
- **Container image** `ghcr.io/bloopdex/tallyset`, with the dashboard included
  ([operations](https://github.com/bloopdex/tallyset/blob/main/docs/operations.md#container)):
  - distroless base, runs as a non-root user (uid 65532);
  - data in `/data`;
  - plain HTTP still refused unless you ask for it.
- `serve --trusted-proxy IP` and `serve --max-instances N`.
- `Strict-Transport-Security` when Tallyset terminates TLS itself.
- An [API stability and deprecation policy](https://github.com/bloopdex/tallyset/blob/main/docs/api/stability.md)
  and an [accessibility statement](https://github.com/bloopdex/tallyset/blob/main/docs/accessibility.md).

### Security
Fixed from the independent review (details in the
[improvement log](https://github.com/bloopdex/tallyset/blob/main/docs/project/improvement-log.md)):
- Password hashing is limited to two hashes per CPU at a time, so a burst of logins cannot exhaust
  memory.
- Behind a proxy, ten wrong passwords for one user locked that user out for everyone (fixed by
  `--trusted-proxy`).
- A consumer token could register unlimited invented instances.
- Slow or idle clients could hold connections indefinitely.
- Account recovery left API tokens working, and the tokens a token had made survived its
  revocation.
- Diffs could show a `secret://` reference for a secret field marked inside `$ref`, `allOf` or
  `additionalProperties`. Every reference is now hidden.
- Terminal escape sequences could reach the CLI through instance reports and names.
- A restored backup is now refused unless every history trigger is present as the migrations
  wrote it.
- Backups are written readable by their owner only.

### Testing
- Fuzzing (cargo-fuzz) in CI, of document parsing and of schema compilation and validation.
- Hostile-input and property tests: deep nesting, alias bombs, huge and malformed input,
  backtracking patterns, and schemas that try to fetch references. A corpus of real-shaped
  documents.
- In CI, an upgrade test from every earlier release's binary, and a test of the container image.
- Every dashboard page checked against WCAG 2.1 AA in both the light and the dark color scheme.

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
- Metric `tallyset_rollouts{state=…}`: open rollouts, and how ended ones ended.

### Known limitations
- One open rollout per application and environment.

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

[Unreleased]: https://github.com/bloopdex/tallyset/compare/v4.0.1...HEAD
[4.0.1]: https://github.com/bloopdex/tallyset/compare/v4.0.0...v4.0.1
[4.0.0]: https://github.com/bloopdex/tallyset/compare/v3.0.0...v4.0.0
[3.0.0]: https://github.com/bloopdex/tallyset/compare/v2.0.0...v3.0.0
[2.0.0]: https://github.com/bloopdex/tallyset/compare/v1.0.0...v2.0.0
[1.0.0]: https://github.com/bloopdex/tallyset/releases/tag/v1.0.0
