# ADR-007: Public name "Tallyset", and amendments made when implementation started

- Status: Accepted (2026-12-27)
- Amends: ADR-002 (annotation names), ADR-003 (`have` carries a version id), ADR-004 (crate layout),
  architecture-proposal.md (config groups deferred; compare-and-swap on `seq`)

## Problem

1. "ConfigHub" was the working name. Phase 0 found it taken: ConfigHub, Inc. sells a configuration
   product under that name, and many repositories and packages use it. The owner's mandate forbids
   publishing under `confighub` without a naming review.
2. Writing the code showed several places where the Phase 0 proposal was more complex than it
   needed to be, or wrong in a detail.

## Naming review (2026-12-27)

Candidates were checked against GitHub (repository search and user/organisation names), crates.io,
npm, a trademark aggregator, web search, and DNS for common domains. Summary:

| Candidate | GitHub repos | crates.io | npm | Notes |
|---|---|---|---|---|
| **tallyset** | 0 | free | free | No web results for the word; no trademark found; GitHub user/org `tallyset` free. |
| confwarden | 0 | free | free | Reads as a security tool. |
| cfgroll | 0 | free | free | Hard to say; "roll" suggests only rollouts. |
| setpoint, muster, bosun, holdfast | ≥100 each | taken | taken | Rejected. |
| keelson, adoptly | ≥100 | — | — | Rejected. |
| stagehold (4), plumbset (3), settlewise (38) | some | — | — | Rejected for existing use. |

Tallyset specifics: the nearest marks found are TALLYSOFT (point-of-sale software), the dead
TALLYUP and the cancelled TALLYSALES, in different classes and spelled differently. Agile Tortoise's
"Tally" counter app calls a feature "tally sets" (a feature name, not a product). DNS: `tallyset.com`
has an SOA record (probably registered, no site); `tallyset.io`, `.dev` and `.org` returned NXDOMAIN.

The name fits the product: it *tallies* which instances run which configuration *set*.

**This is a search, not legal clearance.** No paid trademark search was done and no domain was
bought. If a conflict surfaces, the rename touches the binary, crate and package names, the
annotations, and the cookie name; the database format does not contain the name.

## Decision

1. Public name **Tallyset**. Repository `bloopdex/tallyset`; binary `tallyset`; crates
   `tallyset-core`, `tallyset-server`, `tallyset-cli`, `tallyset-sdk`; npm package
   `@tallyset/sdk` (unpublished until owned); schema annotations `x-tallyset-secret`,
   `x-tallyset-scope`; token prefixes `tsp_` (people and automation) and `tsc_` (consumers);
   environment variables `TALLYSET_*`.
2. "ConfigHub" stays the historical and internal project name: the owner's records, the local
   working folder, and the Phase 0 documents, which are not rewritten (except that private project
   names were replaced by descriptions after 4.0.0).
3. Implementation amendments:
   - **Crates:** four, not six. The store lives in the server crate (one consumer, no second
     backend planned), and the wire types live in `tallyset-core::protocol`, so the SDK depends on
     core and not on the server.
   - **One document per application per environment.** "Config groups" are deferred: nobody has
     asked for them, and an application that needs separate documents can be modelled as separate
     applications. Revisit when a user needs atomic multi-document changes.
   - **`have` is a version id, not a content hash** (`GET /dist/v1/desired?have=<id>`). A rollback
     is a new version with old content; comparing hashes would never deliver it, so its adoption
     could never be tracked. The SDK skips re-applying identical bytes and reports straight to
     `confirmed`.
   - **Compare-and-swap uses `expected_seq`**, the per-environment number users see, not an
     internal row id (`0` = "no version yet").
   - **Canonical form** is compact JSON with object keys sorted (serde_json's map order), which
     matches RFC 8785 for the documents Tallyset accepts. Strict RFC 8785 number formatting is not
     implemented: the hash is an identity within Tallyset, not a cross-implementation signature.
   - **`/metrics` needs an administrator**: the gauges name no project, but counts are still
     operational data.
   - **New projects get four environments** (development, testing, staging, production), and
     production is protected (publishing needs the approver role). Both can be changed.

## Consequences

- No public repository or package uses the name "confighub".
- A conflict found later costs a rename release, not a data migration.
- Config groups and RFC 8785 number canonicalization are recorded limitations, not promises.
