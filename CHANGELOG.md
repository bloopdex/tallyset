# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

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

[Unreleased]: https://github.com/bloopdex/tallyset/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/bloopdex/tallyset/releases/tag/v1.0.0
