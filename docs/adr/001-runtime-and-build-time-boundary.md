# ADR-001: ConfigHub is the runtime lifecycle; a build-time configuration language is the authoring compiler

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.
- Context: the brief requires the boundary with a planned sibling project, a build-time configuration
  language ("the language" below; not public), to be investigated before the architecture is
  accepted. The language is designed as a Go, compiler-style typed DSL that generates deterministic
  files (.env, compose, CI variables, ConfigMaps) and JSON Schema, with "no daemon, no database, no
  runtime". It is at the research stage: no repository, no code.
- Edited after 4.0.0 to replace private project names with descriptions; the decision is unchanged.

## Problem
Both projects mention typed configuration, environments, secret references and drift. Unclear
ownership would duplicate a compiler in ConfigHub or a server in the language.

## Options
1. ConfigHub independent: yes, it must stand alone (the language does not exist).
2. ConfigHub parses the language's source: rejected, because it duplicates the language's compiler.
3. The language compiles a *bundle* that ConfigHub publishes: accepted as a future producer edge.
4. Shared schema: accepted. JSON Schema 2020-12 (ConfigHub profile) is the interchange.
5. Consolidate into one project: rejected. It makes the language a daemon, against its philosophy.
6. The language plus a runtime agent: rejected for the same reason as 5.

## Decision
Split by **time of use**. The language owns authoring and build-time artifacts (DSL, generators,
generated-vs-file drift). ConfigHub owns run time (immutable versions, distribution, consumers,
adoption, compatibility against live consumers, rollouts). ConfigHub accepts plain JSON/YAML/TOML
documents with JSON Schema, and never implements a DSL or a file generator. The bundle format
(resolved document + schema + provenance) is specified by ConfigHub as a draft. The edge activates
only when the language adopts it. The secret reference syntax `secret://provider/path` is
documented with its mapping to the language's `vault:` references.

## Consequences
+ Both identities are preserved; no duplicated compiler.
+ The language's users gain runtime distribution without the language becoming stateful.
- Users without the language write JSON Schema by hand. Mitigation: `confighub schema infer`
  produces a starting schema from an existing document (v2).

## Revisit when
The language has its generators and its JSON Schema output exists. Then specify the bundle
contract on both sides.
