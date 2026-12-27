# ADR-001: ConfigHub is the runtime lifecycle; ConfigLang is the authoring compiler

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.
- Context: the brief requires the ConfigHub/ConfigLang boundary to be investigated before the
  architecture is accepted. ConfigLang (Logseq `ConfigLang`, SoT §6.8) is designed as a Go,
  compiler-style typed DSL that generates deterministic files (.env, compose, CI variables,
  ConfigMaps) and JSON Schema, with "no daemon, no database, no runtime". It is in Phase 0:
  no repository, no code.

## Problem
Both projects mention typed configuration, environments, secret references and drift. Unclear
ownership would duplicate a compiler in ConfigHub or a server in ConfigLang.

## Options
1. ConfigHub independent: yes, it must stand alone (ConfigLang does not exist).
2. ConfigHub parses ConfigLang source: rejected, because it duplicates ConfigLang's compiler.
3. ConfigLang compiles a *bundle* that ConfigHub publishes: accepted as a future producer edge.
4. Shared schema: accepted. JSON Schema 2020-12 (ConfigHub profile) is the interchange.
5. Consolidate into one project: rejected. It makes ConfigLang a daemon, against its philosophy.
6. ConfigLang plus a runtime agent: rejected for the same reason as 5.

## Decision
Split by **time of use**. ConfigLang owns authoring and build-time artifacts (DSL, generators,
generated-vs-file drift). ConfigHub owns run time (immutable versions, distribution, consumers,
adoption, compatibility against live consumers, rollouts). ConfigHub accepts plain JSON/YAML/TOML
documents with JSON Schema, and never implements a DSL or a file generator. The bundle format
(resolved document + schema + provenance) is specified by ConfigHub as a draft. The edge activates
only when ConfigLang adopts it (SoT §7). The secret reference syntax `secret://provider/path` is
documented with its mapping to ConfigLang's `vault:` references.

## Consequences
+ Both identities are preserved; no duplicated compiler.
+ ConfigLang users gain runtime distribution without ConfigLang becoming stateful.
- Users without ConfigLang write JSON Schema by hand. Mitigation: `confighub schema infer`
  produces a starting schema from an existing document (v2).

## Revisit when
ConfigLang reaches Phase 3 (generators) and its JSON Schema output exists. Then specify the bundle
contract on both sides.
