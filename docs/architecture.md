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

Append-only tables (versions, schema versions, adoption events, rollout events, audit events) are protected twice:
a test refuses any `UPDATE`/`DELETE` statement on them in the server's source, and database
triggers abort such statements.

## Compatibility and promotion

Two questions are answered before anything is stored ([ADR-002](adr/002-json-schema-profile-and-compatibility.md)):

- **Is a schema change safe?** `compat::compare` walks the old and new schema over the keywords
  Tallyset analyses (types, required, properties and `additionalProperties`, enums and constants,
  bounds, lengths, patterns, items) and classifies each difference compatible, review or breaking.
  Anything outside that profile is *review*, never silently compatible. The server also validates
  every environment's current document against the new schema.
- **Will running instances accept this document?** Consumers declare the schema version they were
  built for. Before publishing, the document is validated against each declared version with an
  active consumer. This is exact, not a heuristic: it is the same validation the old schema would
  do. A failure refuses the publish unless forced, and a forced publish is audited.

**Promotion** copies an environment's current version to another as a new version, recording
`promoted_from`. Fields marked `x-tallyset-scope: environment` keep the target's values, or are
left out if the target has none. The result goes through the same validation, consumer checks and
compare-and-swap as any publish.

## Progressive delivery

A rollout ([ADR-008](adr/008-progressive-delivery.md)) answers "what should this instance run" per
instance while it is open: an instance is in the rollout when its labels match the selector and
`SHA-256(rollout id ‖ instance id) mod 10000` is below the step's percentage (in hundredths), so the
choice is stable and each step adds instances without removing any. The head stays the starting
version until the last step completes; instances outside the rollout keep receiving it. A clock
in the server (every second) evaluates open rollouts: start scheduled ones, advance a step held
long enough with enough confirmations, and pause or roll back when the share of rejected or failed
instances exceeds the limit. Ending a live rollout early publishes the starting content as a new
version, because an instance's running version only moves forward. One rollout can be open per
application and environment; publish, rollback and promote wait for it. Every transition is
recorded in the append-only `rollout_events` table and the audit log.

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
preceded by an automatic `VACUUM INTO` backup. A lock file (`tallyset.lock`) keeps a second server or a restore off a data directory in use.
Backups are verified after writing (full integrity check); a restore verifies first, moves the
current database aside and puts it back on failure. One connection behind a mutex serves all requests;
measured limits are in [benchmarks.md](benchmarks.md).

## Dashboard

React 19 and React Router, built by Vite into static files that the server serves with a strict
Content-Security-Policy (no inline scripts or styles). It talks only to `/api/v1` with the session
cookie and CSRF header. Views refresh by polling (5–10 s); see [ADR-003](adr/003-level-triggered-distribution.md)
for why there is no push channel yet.

## What Tallyset is not

Not a secret store (see [ADR-005](adr/005-secrets-are-references.md)), not a feature-flag service,
not a build-time configuration language (that is a build-time tool's job; JSON Schema is the interchange,
[ADR-001](adr/001-runtime-and-build-time-boundary.md)), and not clustered: one process, one file.
