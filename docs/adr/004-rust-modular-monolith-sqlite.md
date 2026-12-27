# ADR-004: Rust modular monolith, axum, SQLite (WAL); control and distribution planes as separate modules

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.

## Problem
A stack and deployment shape for a solo-maintained infrastructure service that must be simple to
install, back up and reason about.

## Options
Rust (chosen) · Go (ConfigLang's planned stack; not installed here; no code to share) ·
Kotlin/Spring (JVM not installed; Apollo/Nacos already occupy "Java config server") · TypeScript/Node
(weaker single-binary story). Storage: SQLite (chosen) · PostgreSQL (operational weight; reserved
for an evidence-based HA need) · embedded KV (no SQL for audits and reports).

## Decision
A Rust workspace (core / store / protocol / server / cli / sdk), axum, rusqlite (bundled), one binary
`confighub` with `serve`. Control plane `/api/v1` and distribution plane `/dist/v1` are separate
routers with separate credential types, sharing the core and the store.

## Consequences
+ Matches the proven BloopLab server pattern (Weftcheck, Vaultline Dashboard 2.0).
+ Single-file state, backed up by Vaultline.
- Single node. Availability relies on SDK last-known-good. This is documented as a limitation until
  v4 evaluates HA.

## Revisit when
The v4 availability evaluation shows that LKG is insufficient for a real deployment (e.g. new
consumers must be able to bootstrap during server maintenance). Candidates then: a read-only
replica serving `/dist`, or PostgreSQL.
