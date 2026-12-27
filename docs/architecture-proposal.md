# ConfigHub — Initial Architecture Proposal (Phase 0)

Status: proposed, awaiting owner approval (2026-12-27). Decisions: ADR-001…006 (`docs/adr/`, Proposed).

## 1. Shape

A **modular monolith**: one Rust binary, `confighub`, with a `serve` subcommand. The control plane
(authoring, validation, publication, audit) and the distribution plane (desired-version long poll,
reports) are **separate modules with separate routers and credentials**. They share the domain core
and the database, so they can be split into processes later if measurements justify it (ADR-004).
No microservices, broker or cache tier.

```
 CLI (confighub)  Dashboard (React)            Applications + SDK (Rust / TS)
        │  API token   │ session+CSRF                 │ consumer token
        ▼              ▼                              ▼
 ┌──────────────── HTTP (axum, rustls optional) ─────────────────────────┐
 │  control-plane router (/api/v1)      │  distribution router (/dist/v1) │
 └───────────────┬──────────────────────┴───────────────┬────────────────┘
                 ▼                                       ▼
 ┌──────────── application services (use cases, authz, audit) ──────────┐
 │ registry · schemas · drafts/publish · diff · rollback · consumers ·   │
 │ compatibility · environments · rollouts · audit                       │
 └───────────────┬───────────────────────────────────────────────────────┘
                 ▼
 ┌──────────── domain core (pure; no I/O, no HTTP, no SQL) ─────────────┐
 │ canonical document & hashing · schema profile · validator facade ·   │
 │ semantic diff · merge (RFC 7396) · state machines · compat verdicts  │
 └───────────────┬───────────────────────────────────────────────────────┘
                 ▼ ports (traits)
 ┌──────────── adapters ────────────────────────────────────────────────┐
 │ SQLite store (migrations, WAL) · clock · id gen · password hasher    │
 └───────────────────────────────────────────────────────────────────────┘
```

Crates (proposed): `confighub-core` (domain, pure), `confighub-store` (SQLite),
`confighub-server` (services + routers), `confighub-cli` (binary, includes `serve`),
`confighub-sdk` (Rust client), `confighub-protocol` (wire types shared by server and Rust SDK);
`sdk/typescript`; `web/` (dashboard). The dependency direction points inward: core depends on
nothing in the workspace.

## 2. Canonical model (one formal model, SoT §4.6)

```
Project ─┬─ Application ─┬─ ConfigGroup (a named document, e.g. "payments-service")
         │               │     ├─ SchemaVersion*      (immutable: n, JSON Schema, hash)
         │               │     └─ per Environment:
         │               │          ├─ Draft*          (mutable, base_version, author)
         │               │          └─ Version*        (immutable, see below)
         ├─ Environment* (dev, test, staging, prod; ordered promotion path)
         ├─ Consumer*    (instance of an Application in an Environment)
         ├─ Policy*      (approval rules, retention, protected environments)
         └─ AuditEvent*  (append-only)
```

**Version** (immutable, insert-only):
`id (ULID)`, `config_group`, `environment`, `seq` (per group+env, 1, 2, 3…),
`content` (canonical JSON bytes), `content_hash` (SHA-256 of canonical bytes),
`schema_version`, `parent_version`, `rollback_of?`, `promoted_from?`, `author`, `message`,
`created_at`, `validation_report` (stored), `provenance` (per-field: base | overlay).

**Consumer**: `id`, `application`, `environment`, `instance_id` (client-chosen, stable per process),
`app_version`, `schema_requirement` (the SchemaVersion it was built against), `labels`
(for rollout groups), `first_seen`, `last_seen`, `current_version`, `effective_hash?`.

**Adoption** (one row per consumer × version, monotone state):

```
 PENDING ──► DELIVERED ──► APPLIED ──► CONFIRMED
    │            │            │
    │            ├──► REJECTED (validation/compat/app veto; consumer stays on LKG)
    │            └──► FAILED   (apply error; reverted to LKG)
    └──► SUPERSEDED (a newer desired version assigned before this one was applied)
 Consumer liveness (orthogonal): ACTIVE / STALE (silent > threshold) / RETIRED
```

- **PENDING**: the version is the consumer's desired version, and the consumer has not acknowledged it.
- **DELIVERED**: the consumer *reported* receipt of exactly this hash. A sent response does not
  count, because the server cannot know it arrived.
- **APPLIED**: the SDK atomically swapped the active snapshot (consumer report).
- **CONFIRMED**: the application confirmed health with the config after apply (an explicit SDK
  call or health hook). v2. This is the step OpAMP lacks.
- Server-side **ACKNOWLEDGED** in the brief's lifecycle = the server has durably recorded the
  consumer's terminal report. It is not a separate consumer state; the report row's commit is the
  acknowledgment, and the response to the report confirms it.

**Publication lifecycle** (version level, the brief's §5.6 mapped):

```
DRAFT ─validate─► VALIDATED ─approve─► APPROVED ─publish─► PUBLISHED ─target─► AVAILABLE
  │                  │                     │                                   (per env/rollout)
  └► CANCELLED       └► (edit → DRAFT)     └► REJECTED (approval denied)
Per consumer after AVAILABLE: PENDING → DELIVERED → APPLIED → CONFIRMED (see above)
```

In v1 the approval step is automatic unless the environment has a policy. Policies (required
approvers, protected environments) arrive in v3 together with the workflow UI.

## 3. Distribution protocol (ADR-003)

Level-triggered. **The server owns "desired"; the consumer owns "current".**

```
GET  /dist/v1/desired?consumer={id}&have={version_id|none}&wait=30
     200 {version_id, seq, content_hash, schema_version, document}   if desired ≠ have
     204                                                             if unchanged after wait
POST /dist/v1/consumers            register/refresh (idempotent on instance_id)
POST /dist/v1/reports              {consumer, version_id, content_hash, state, reason?,
                                    effective_hash?, seq}
```

Guarantees, stated precisely:
- **Convergence**: a consumer that can reach the server eventually holds its current desired
  version. Intermediate versions may be skipped, by design.
- **At-least-once** delivery of the desired version. Duplicates are harmless because the SDK
  no-ops on a known hash.
- **Reports are idempotent** on (consumer, version, state) and **monotone**: a report that would
  move a state backwards is ignored and logged. `seq` orders a single consumer's reports.
- **No exactly-once claim.** No ordering guarantee across consumers.
- **Server unavailable**: the SDK keeps serving LKG from its local cache and retries with jittered
  exponential backoff (cap 60 s).
- **Server restart**: parked long polls get a connection error and retry. Nothing is lost,
  because no in-memory state is authoritative.

## 4. Validation and compatibility (ADR-002)

1. Parse (JSON/YAML/TOML; duplicate keys rejected; size limit), then canonicalize (sorted keys,
   RFC 8785-style numbers and strings), then hash.
2. Validate against the group's JSON Schema 2020-12. Errors carry an instance JSON Pointer, the
   schema keyword, the expected value and the actual *shape*. Values are printed only for
   non-secret fields.
3. ConfigHub rules: secret-marked fields (`"x-tallyset-secret": true`) must match `secret://…`;
   `deprecated` fields produce warnings; `x-tallyset-scope: environment` drives promotion.
4. **Compatibility (v2):** for each distinct `schema_requirement` among ACTIVE consumers of the
   target environment, validate the candidate document against *that* schema → per-consumer verdict
   `compatible | incompatible(paths, reasons) | review(unsupported keywords)`. Plus a structural
   schema diff (profile keywords) classifying removed-required, type change, new required,
   narrowed enum/range, deprecated-in-use. Policy decides whether *incompatible* blocks publish
   (default: blocks in protected environments; `--force` requires a reason that is audited).

## 5. Storage (ADR-004)

SQLite in WAL mode with `synchronous=FULL`. Versioned forward-only migrations, with an automatic
pre-migration backup file (the Recall/PaperFlow pattern). Insert-only tables (`versions`,
`schema_versions`, `audit_events`, `reports`) have no UPDATE or DELETE statements in code (enforced
by a test that greps the store crate). Retention archives versions but never deletes one that a
consumer currently runs or that is an environment head.

## 6. Security model (ADR-005, ADR-006)

| Principal | Credential | Can |
|---|---|---|
| Human (dashboard) | Username + Argon2id password → `__Host-` session cookie + CSRF token | Per-project role |
| Human/automation (CLI, CI) | API token `chp_…` (shown once, stored as SHA-256, scoped to projects + role, expiry, rotation with overlap) | Per token scope |
| Consumer | Consumer token `chc_…` scoped to (project, application, environment) | Only `/dist/v1/*` for that scope |

Roles per project: `owner`, `maintainer` (edit, publish to unprotected envs), `approver`
(approve, publish to protected envs), `viewer`. Default deny. Every service method takes an
authorization context, and cross-project access tests exist for every route.

Hardening defaults: request body limit (1 MiB default for documents, configurable), per-token and
per-IP rate limits, request timeouts, no CORS by default, strict CSP for the dashboard, TLS via
rustls (`--tls-cert/--tls-key`) or a documented reverse proxy, a refusal to bind non-loopback
without TLS unless `--insecure-allow-plaintext`, and structured logs that never contain document
bodies or tokens.

## 7. Observability

JSON-lines logs. Prometheus metrics: `confighub_versions_published_total`,
`confighub_validation_failures_total`, `confighub_consumers{state}`,
`confighub_adoption{state}`, `confighub_longpoll_active`, `confighub_report_latency_seconds`,
`confighub_publish_to_applied_seconds` (histogram). Endpoints: `/healthz`, `/readyz`.
`confighub doctor` arrives in v4.

## 8. CLI surface (initial)

```
confighub login --server URL            confighub logout
confighub project create|list|show
confighub app create|list  --project P
confighub env create|list  --project P
confighub schema push FILE --group G     confighub schema versions G
confighub config validate FILE [--schema FILE | --group G]      (offline-capable)
confighub config publish FILE --group G --env E -m MSG
confighub config versions G --env E      confighub config show G --env E [--version N]
confighub config diff G --env E --from N --to M | confighub config diff G staging production
confighub config rollback G --env E --version N -m MSG
confighub consumers list --project P [--env E] [--state ...]
confighub status [--project P]
confighub serve --data DIR [--listen ADDR] [--tls-cert ...]
Global: --output human|json, --server, --token-file; exit 0 ok, 1 finding (invalid/incompatible),
        2 usage/config error, 3 auth, 4 conflict, 5 server/network
```

## 9. Testing strategy (summary; full TESTING.md in Phase 1)

Unit (core: canonicalization, diff, merge, state machines, verdicts) · property tests (canonical
hash stable under key order and format; diff/merge round-trips; state monotonicity under random
report orders) · fuzz (document parsers, schema loading) · integration (real SQLite, real HTTP) ·
**failure injection** (server killed mid-publish, network partition during long poll, duplicate
and reordered reports, consumer crash mid-apply, corrupt DB page, expired tokens) · contract tests
(OpenAPI vs server; SDK vs server) · security (cross-project access, secret leakage scans across
logs, responses, audit and CLI output) · e2e (CLI + SDK + server processes; Playwright + axe for
the dashboard) · benchmarks (validate, publish, diff, long-poll fan-out at 1k/10k consumers).
