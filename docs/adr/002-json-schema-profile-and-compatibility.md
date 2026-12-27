# ADR-002: JSON Schema 2020-12 with a ConfigHub profile; compatibility by validation against consumers' schemas

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.

## Problem
Validation needs a formal, language-neutral foundation, and compatibility analysis needs decidable,
explainable rules. General JSON Schema compatibility is subsumption, which is hard: CUE's own
tooling only answers yes/no, and Grafana Thema found open-struct subsumption confusing.

## Options
JSON Schema (chosen) · CUE (Go-only, yes/no subsumption) · Protocol Buffers (wire-oriented, no
constraints) · custom DSL (a build-time configuration language's job, ADR-001).

## Decision
1. Documents are validated with JSON Schema 2020-12 via the Rust `jsonschema` crate.
2. **Exact compatibility = validation.** A candidate document is compatible with a consumer iff it
   validates against the schema version that consumer declared it was built with. This is
   decidable for the full spec.
3. **Explanatory schema diff** runs only over a profile: `type, properties, required,
   additionalProperties:false, items, enum, const, minimum/maximum(+exclusive), minLength/maxLength,
   pattern, format, default, deprecated, oneOf of const (enums)`. Any other keyword produces a
   `review` verdict with the keyword named. It never passes silently.
4. ConfigHub annotations: `x-tallyset-secret`, `x-tallyset-scope: shared|environment`.
5. Cross-field rules use standard `if/then/else`, `dependentRequired` and `dependentSchemas`.
   There is no custom rule language.

## Consequences
+ Exact answers where they matter (concrete document vs concrete consumer).
+ Classifications are deterministic and fixture-testable (a pattern proven in an earlier API contract checker).
- Schema-to-schema questions outside the profile need a human (the review verdict).

## Revisit when
Users routinely hit `review` for a keyword. Then add that keyword to the profile, with fixtures.
