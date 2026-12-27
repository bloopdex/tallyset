# ADR-003: Level-triggered distribution over HTTP long polling; reports as monotone, idempotent state

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.

## Problem
Delivery must survive network failures, reconnection, duplicates, missed updates, stale and offline
consumers, without claiming exactly-once.

## Options
Event stream with offsets (etcd watch / Kafka-like): has a compaction/missed-event class and needs
a relist path anyway · SSE: good latency, but proxy buffering issues · WebSockets: bidirectional
state for no gain · **long polling on desired state** (Apollo/Consul pattern) · plain polling.

## Decision
The consumer repeatedly asks for its *desired* version, given the version it *has*. The server
answers immediately when they differ, or parks up to `wait` seconds. Reports (DELIVERED, APPLIED,
REJECTED, FAILED, CONFIRMED) are POSTs keyed by (consumer, version, state), monotone, and
idempotent. Guarantee: convergence plus at-least-once delivery. Intermediate versions may be
skipped. No exactly-once.

## Consequences
+ Missed updates and duplicates are impossible or harmless by construction; nothing needs compacting.
+ Any HTTP client in any language can integrate (OpenAPI contract).
- One parked request per consumer. Measured in Phase 5. SSE is the v3 option if the numbers call for it.

## Revisit when
Benchmarks show long-poll fan-out costs (memory/FDs at 10k consumers) beyond the target, or
latency requirements under 1 s appear.
