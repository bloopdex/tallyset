# Tallyset roadmap

Approved 2026-12-27. Phases and releases follow the owner's build mandate; the Phase 0 proposal
(under the working name ConfigHub) is kept in [research/phase-0-roadmap.md](research/phase-0-roadmap.md).
Nothing is marked done without evidence (test output, CI run, release URL). The
[improvement log](project/improvement-log.md) records the loop that follows each milestone.

## Phase 0: Research (done)
Research, product definition, architecture proposal, ADR-001…006, verdict BUILD (narrowed).
Approved by the owner, and the name chosen (ADR-007).

## Phase 1: Foundation (done)
Repository, Rust workspace, axum server, SQLite with forward-only migrations and a backup before
each migration, JSON logs, error model, API conventions, CI, test infrastructure, documentation.

## Phase 2: Core MVP → v1.0.0 (released: [v1.0.0](https://github.com/bloopdex/tallyset/releases/tag/v1.0.0))
Registry (projects, applications, environments, members); schemas; validation; immutable versions;
publish with compare-and-swap; history; diffs; consumer registration and tokens; desired version;
long-poll retrieval; adoption states and reports; rollback; audit; CLI; Rust and TypeScript SDKs;
OpenAPI document; dashboard v1.
**Acceptance:** an operator publishes a version and sees, per instance, whether it was delivered,
applied, confirmed, rejected or failed, and why, from both the CLI and the dashboard.

## Phase 3: Reliability → v2.0.0 (released: [v2.0.0](https://github.com/bloopdex/tallyset/releases/tag/v2.0.0))
Promotion between environments (`x-tallyset-scope: environment` fields stay per environment);
schema compatibility analysis and per-consumer compatibility checks before publish; missed-update
recovery and adoption history views; diagnostics (`tallyset doctor`); Prometheus metrics; online
backup and verified restore; migration safety tests; dogfooding on a real consumer. (Finer RBAC
moved to Phase 4, where approvals need it.)
**Acceptance:** a change is checked against the schemas its consumers declared before it is
published, and the recovery paths are tested.

## Phase 4: Progressive delivery → v3.0.0 (released: [v3.0.0](https://github.com/bloopdex/tallyset/releases/tag/v3.0.0))
Rollouts: consumer groups by labels, deterministic percentage buckets, scheduled starts, rollout
status, failure thresholds with automatic pause or rollback, approvals, pause/resume, audit.
Finer RBAC: who may approve, start or stop a rollout in which environment.
Server-sent events only if measurements show long polling is the bottleneck.
**Acceptance:** a change rolls out progressively with visible progress, and stops itself when
instances reject or fail it.

## Phase 5: Hardening → v4.0.0 (released: [v4.0.0](https://github.com/bloopdex/tallyset/releases/tag/v4.0.0))
Threat model and security review; parser fuzzing; benchmarks with a documented baseline; upgrade
tests from every earlier major's database; audit export; retention; deployment documentation
(systemd, container, reverse proxy, TLS); accessibility audit; API stability and deprecation policy.
**Acceptance:** the owner's RELEASE and MAINTENANCE criteria, with evidence.
