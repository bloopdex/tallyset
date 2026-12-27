# Baseline report: from Phase 0 to implementation (2026-12-27)

Written when the owner approved the build mandate, before the first commit. It records what existed,
what was approved, what had to change, what remained, and what the first milestone delivers.

## 1. What already existed

| Item | State |
|---|---|
| Phase 0 research (competitors, 20 hard problems, technology, ConfigLang boundary, naming collision) | `docs/research/phase-0-research.md`, complete |
| Product definition, evaluation (6.9 / 10, verdict BUILD with narrowed scope), risk register | `docs/product.md`, complete |
| Architecture proposal (modular monolith, adoption state machine, distribution protocol, security model) | `docs/architecture-proposal.md`, complete |
| ADR-001 … ADR-006 | `docs/adr/`, Proposed |
| Roadmap v0.x → v4.0.0 | `docs/roadmap.md`, Proposed |
| Repository, code, CI, releases | none (by design: the approval gate) |
| BloopLab records | no ConfigHub entry in the Source of Truth or Logseq yet |

## 2. What was approved

The owner approved the BUILD verdict, the narrowed scope, the architecture proposal, product
definition and roadmap, ADR-001 to ADR-006 (subject to amendments), Phase 1 onward, and creating
and publishing the repository, CI and releases. The public name needed a naming review first.

## 3. What needed amendment

| Amendment | Recorded in |
|---|---|
| Public name Tallyset (naming review with evidence) | ADR-007 |
| `x-confighub-*` annotations → `x-tallyset-*` | ADR-002, ADR-005, architecture proposal (edited) |
| Six crates → four (store inside the server, protocol inside core) | ADR-007 |
| Config groups deferred; one document per application per environment | ADR-007 |
| `have` = version id (rollbacks must be delivered and tracked) | ADR-007 |
| Compare-and-swap on the visible `seq` | ADR-007 |
| Roadmap phases realigned to the mandate (Phase 2 → v1, 3 → v2, 4 → v3, 5 → v4); adoption tracking ships in v1, not later | `docs/roadmap.md` (rewritten) |
| ADRs 001–006 moved to Accepted | the ADR files |

## 4. What remained unimplemented (at this baseline)

Everything: no code, no repository. The roadmap lists the work per phase.

## 5. What the first milestone delivers (v1.0.0, "Reliable configuration management MVP")

The smallest product that answers the question the project exists for: *which instances run which
configuration version, which failed to adopt it, and why.*

- Projects, applications, environments, members with roles.
- JSON Schema 2020-12 schemas, versioned and immutable; secret fields that accept only
  `secret://` references; values never echoed in diagnostics.
- Documents in JSON, YAML or TOML, canonicalized and content-hashed; immutable versions;
  publish as compare-and-swap; diffs with secret masking; rollback as a new version; audit log.
- Consumer registration and per-environment consumer tokens; long-poll delivery; adoption reports
  (`pending → delivered → applied → confirmed`, or `rejected` / `failed`), idempotent and monotonic,
  hash-checked; stale detection; per-consumer history.
- `tallyset` CLI (server, admin, control plane), Rust SDK (cache, local secret resolution, revert on
  failed health check), TypeScript SDK, operational dashboard, OpenAPI document.
- CI, release artifacts with checksums, documentation.
