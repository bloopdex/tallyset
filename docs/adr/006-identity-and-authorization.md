# ADR-006: Three principal types, per-project roles, default deny

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.

## Decision
Humans: Argon2id passwords, `__Host-` session cookies, CSRF tokens (the pattern of
the owner's earlier Rust servers). Automation: API tokens (`chp_`) shown once and stored as SHA-256 hashes,
scoped to projects and a role, with expiry and overlapping rotation. Consumers: consumer tokens (`chc_`)
scoped to (project, application, environment), valid only on `/dist/v1`. Roles: owner,
maintainer, approver, viewer. Default deny. Every service call carries an authorization context.
Every route has a cross-project denial test. Rate limits apply per token and per address.

## Revisit when
OIDC/SSO is requested by a real deployment (v4 candidate, only on evidence).
