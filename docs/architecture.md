# Architecture

Tallyset is one Rust binary (a modular monolith) with one SQLite database, a React dashboard
served by the same process, and thin SDKs. The decisions behind it are in [adr/](adr/); this page
describes what exists.

```
            operators                                      applications (many instances)
   ┌──────────────┬───────────────┐                      ┌──────────────────────────────┐
   │ dashboard    │ tallyset CLI  │                      │ SDK (Rust / TypeScript)      │
   │ (web/, React)│ (crates/cli)  │                      │ secrets resolved here ──► vault, env, files
   └──────┬───────┴───────┬───────┘                      └──────────────┬───────────────┘
          │ session+CSRF  │ API token                                   │ consumer token
          ▼               ▼                                             ▼
   ┌──────────────────────────────────────────────────────────────────────────────────┐
   │ tallyset serve (crates/tallyset-server, axum)                                     │
   │  access layer: rate limit · security headers · request log · metrics              │
   │  /api/v1  control plane (api.rs, auth.rs)      /dist/v1  distribution (dist.rs)   │
   │  validation, canonical form, diff (crates/tallyset-core)   notifier (long-poll)   │
   └───────────────────────────────────┬──────────────────────────────────────────────┘
                                       ▼
                          SQLite (WAL, synchronous=FULL), one file
```

## Crates

| Crate | Responsibility |
|---|---|
| `tallyset-core` | Pure logic, no I/O: document parsing (JSON, YAML with duplicate-key rejection, TOML) into canonical JSON and its SHA-256 hash; schema compilation and validation (JSON Schema 2020-12 plus `x-tallyset-secret`; the standard `deprecated` gives warnings); structural diff with masking; the adoption state machine; protocol types. |
| `tallyset-server` | HTTP server, storage, authentication and authorization, distribution, metrics, administration (bootstrap, tokens, backup). |
| `tallyset-cli` | The `tallyset` binary: `serve`, `admin`, and a client for the control plane. |
| `tallyset-sdk` | Rust consumer SDK. `sdk/typescript` is the TypeScript equivalent. |

## Model

- A **project** has **environments** (ordered; some protected) and **applications**.
- An application has a history of **schema versions** (immutable).
- For each application and environment there is a sequence of **versions** (immutable): canonical
  document, content hash, schema version it was validated against, author, message, and
  `rollback_of` when it restores an earlier one. The **head** is the newest; publishing is
  compare-and-swap on the head's sequence number (`expected_seq`).
- A **consumer** is one running instance (`instance_id`) of an application in an environment. For
  each version it has seen, an **adoption** row holds its state and per-state timestamps; every
  report is also appended to **adoption events**. A consumer's *running version* only moves forward
  and falls back when the running version reports `failed`.
- **Audit events** record every change with actor, action, target and details (never values).

Append-only tables (versions, schema versions, adoption events, audit events) are protected twice:
a test refuses any `UPDATE`/`DELETE` statement on them in the server's source, and database
triggers abort such statements.

## Distribution

Level-triggered and at-least-once ([ADR-003](adr/003-level-triggered-distribution.md)). A consumer
asks for the desired version, passing the version id it has; the server answers at once if the
head differs, otherwise waits (long poll, up to 60 s) on an in-process notifier that publishing
wakes. The consumer subscribes before reading, so a publish between read and wait is not missed.
Reports are validated against the state machine: duplicates and regressions are recorded but do
not change state; a report must carry the version's content hash.

## Storage

SQLite through `rusqlite` with the bundled library: WAL journal, `synchronous=FULL`, foreign keys
on, an integrity check at start, migrations tracked in `user_version`, each in a transaction and
preceded by an automatic `VACUUM INTO` backup. One connection behind a mutex serves all requests;
measured limits are in [benchmarks.md](benchmarks.md) when published.

## Dashboard

React 19 and React Router, built by Vite into static files that the server serves with a strict
Content-Security-Policy (no inline scripts or styles). It talks only to `/api/v1` with the session
cookie and CSRF header. Views refresh by polling (5–10 s); see [ADR-003](adr/003-level-triggered-distribution.md)
for why there is no push channel yet.

## What Tallyset is not

Not a secret store (see [ADR-005](adr/005-secrets-are-references.md)), not a feature-flag service,
not a build-time configuration language (that is ConfigLang; JSON Schema is the interchange,
[ADR-001](adr/001-confighub-configlang-boundary.md)), and not clustered: one process, one file.
