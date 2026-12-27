# ConfigHub — Roadmap and Implementation Plan (Phase 0 proposal)

Status: proposed, awaiting owner approval (2026-12-27). Lifecycle: SoT §15. Each phase has an
objective, tasks, and a verifiable Definition of Done (DoD). No phase is marked done without
evidence (test output, CI run id, release URL).

## v0.x: Research and development

### Phase 0: Research & Configuration Model (this phase)
- DoD: ☑ research record · ☑ competitor comparison · ☑ problem statement, users, positioning,
  differentiation · ☑ evaluation + verdict · ☑ risk register · ☑ data model + architecture proposal
  · ☑ technology evaluation · ☑ ConfigLang assessment (ADR-001) · ☑ MVP definition · ☑ roadmap
  · ☐ **owner approval** · ☐ **owner naming decision** (blocking for a public repository only)

### Phase 1: Foundation (→ v0.1.0)
Prerequisite: approval. Tasks:
1. `git init`, workspace (core/store/protocol/server/cli/sdk), rust-toolchain pin, rustfmt, clippy `-D warnings`.
2. Error model (typed errors → exit codes and HTTP problem+json), JSON-lines logging, config for `serve`.
3. SQLite store: connection setup (WAL, FULL sync, foreign keys), forward-only migrations, pre-migration backup, `schema_version` refusal for future DBs.
4. Core: canonical JSON (parse JSON/YAML/TOML, duplicate-key rejection, size limit, RFC 8785-style serialization) + SHA-256 content hash; property tests (format/key-order invariance).
5. `confighub serve` skeleton with `/healthz`, `/readyz`, body limits, timeouts; `confighub --version`.
6. CI (GitHub Actions, once a repository exists): fmt, clippy, test (ubuntu + windows), cargo-deny, cargo-audit.
7. Docs skeleton: README, PROJECT, ROADMAP, ARCHITECTURE, SECURITY, CONTRIBUTING, CHANGELOG, TESTING, RELEASE; ADRs moved to Accepted.
- DoD: skeleton builds and tests green locally and in CI; canonicalization property tests pass; logging and error model documented.

### Phase 2: Registry, Schemas, Validation, Immutable Versions (→ v0.2.0)
Projects/applications/environments/config groups; schema versions; validator facade with located
errors; secret-reference rule; drafts with base version; publish as compare-and-swap; insert-only
versions; semantic diff (path-level added/removed/changed, secrets masked); rollback as new version;
audit events. CLI: project/app/env/schema/config validate|publish|versions|show|diff|rollback.
- DoD: an invalid document can never become a version (property and fuzz tests); concurrent publish yields exactly one winner (concurrency test); no UPDATE/DELETE on immutable tables (enforced test); diff fixtures.

### Phase 3: Distribution, Consumers, SDKs (→ v0.3.0)
Consumer registration; `/dist/v1/desired` long poll; reports with monotone idempotent state; STALE
detection; Rust SDK (cache, LKG, atomic swap, validation, backoff, reports); TypeScript SDK (same
contract); OpenAPI document; contract tests.
- DoD: failure-injection suite green (server restart mid-poll, partition, duplicate/reordered reports, consumer crash mid-apply, server down at consumer start → LKG); SDK-vs-server contract tests in both languages.

### Phase 4: Security, Audit, CLI and Dashboard v1 (→ v0.4.0)
Users/sessions/CSRF, API and consumer tokens (hash at rest, expiry, rotation), roles, rate limits,
TLS listener and plaintext refusal; audit views; `confighub status` and `consumers list`;
dashboard v1 (overview, config editor with live validation, version history and diff, consumers and
adoption, audit). Playwright + axe.
- DoD: cross-project denial test for every route; secret-canary scans across logs, responses, audit, CLI and dashboard; e2e acceptance scenario (product.md §8) automated.

### Phase 5: Hardening, Testing, Performance (→ v1.0.0-rc)
Fuzzing (parsers, schema load), corrupt-DB handling, benchmark baseline (validate, publish, diff,
retrieval, long-poll fan-out 1k/10k, report ingestion), measured targets, security review, docs pass.
- DoD: baseline committed with methodology and hardware; targets set from the baseline; failure-mode matrix closed.

## v1.0.0: Reliable Configuration Management MVP
Release checklist: CI green on the tag, artifacts (Linux musl, Windows; SHA256SUMS), installers,
clean-download verification, release notes with upgrade, known limitations and verification
instructions. **Acceptance:** product.md §8 scenario passes end to end from the published binary.

## v2.0.0: Advanced Configuration Lifecycle
Compatibility engine (ADR-002) with publish gating and reports; CONFIRMED state and health hook;
environment inheritance (RFC 7396 overlays with provenance), promotion with scope rules and
validation, environment diff and drift (adoption, effective, environment); `schema infer`;
Prometheus metrics; finer authorization (protected environments); CLI workflows (promote, compat);
dogfooding on a real consumer. **Acceptance:** a change is evaluated against registered consumers
before publish and propagated with observable adoption results.

## v3.0.0: Progressive Configuration Platform
Rollouts (immediate, consumer group by labels, deterministic percentage buckets, scheduled,
manual gates, staged across environments), pause/resume/abort, auto-pause on REJECTED/FAILED rate,
rollback of an in-flight rollout; approval workflows and policies; SSE only if Phase 5 numbers
justify it; performance work driven by measurements; security hardening review. **Acceptance:**
complex multi-application changes can be rolled out with observable progress, and rolled back safely.

## v4.0.0: Mature Infrastructure Platform
Availability evaluation (ADR-004 revisit) and the chosen design; backup/restore and online
migration tooling (`confighub admin backup|restore|migrate`), upgrade tests from every prior major's
database; hash-chained audit and export; retention and governance policies; `confighub doctor`;
stable API v1 with a published OpenAPI document and a deprecation policy; SDK maturity (both
languages); dashboard polish and accessibility audit; deployment documentation (systemd, Docker,
reverse proxy, TLS). **Acceptance:** SoT §15 RELEASE and MAINTENANCE criteria, plus the brief's
Part 15 checklist, with evidence.

Each major is followed by an improvement loop (inspect → evidence → root cause → change → test →
document). A loop records its findings even when none lead to a change. Features are not added to
make a release look larger.
