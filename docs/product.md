# ConfigHub — Product Definition (Phase 0)

Status: proposed, awaiting owner approval (2026-12-27). Evidence: `docs/research/phase-0-research.md`.

## 1. Problem statement

Teams can publish configuration. They cannot answer, with evidence:

1. **Is this configuration valid?** Valid for the schema it claims, and for the schema each running
   application version was built against.
2. **Who is running it?** Which instances received it, applied it, rejected it, or never asked.
3. **Did it work?** Applied is not the same as healthy.
4. **How do I undo it?** As a recorded, auditable operation, not a re-typed value.

ConfigHub treats configuration as a versioned engineering resource with that lifecycle.

## 2. Target users

| Profile | Situation | Need |
|---|---|---|
| **Solo engineer / small team running several self-hosted services** (the owner: a SaaS API, a VPS-hosted application, and two self-hosted tool servers) | Settings live in `.env` files on VPSes and change by SSH + restart | Change runtime settings without redeploying, with validation, history, rollback, and visibility of which process picked them up |
| **Platform engineer at a 5–50 service company without Kubernetes-native tooling** | Apollo/Nacos are too heavy (Java + MySQL); AppConfig/Azure tie them to a cloud | A single self-hosted binary with schema validation and adoption tracking |
| **Application developer** | Ships a new app version that needs a new config field | Learns *before publishing* that 3 instances still run the old version and would reject it |

Not targeted: organizations that need hosted multi-tenant SaaS, feature-experimentation teams
(Unleash/LaunchDarkly), or Kubernetes-manifest fleets (ConfigHub Inc., Argo, Flux).

## 3. Positioning

> **ConfigHub is a self-hosted runtime configuration service that knows whether your change
> worked.** Every version is validated and immutable. Every consumer declares the schema it
> understands. Every publish shows, beforehand, which running instances it would break, and
> afterwards which instances received, applied, rejected or confirmed it.

## 4. Differentiation

| Capability | Apollo / Nacos | AWS AppConfig | Spring Cloud Config / Consul | **ConfigHub** |
|---|---|---|---|---|
| Self-hosted, single binary | ✗ (Java + DB) | ✗ | partial | ✓ |
| Schema validation before publish | ✗ | ✓ (draft 4 / Lambda) | ✗ | ✓ (2020-12, located errors) |
| Compatibility vs **live consumers' schemas** | ✗ | ✗ | ✗ | ✓ (core) |
| Delivered vs applied vs confirmed, per instance | fetched/pushed only | ✗ | ✗ | ✓ (core) |
| Immutable versions + rollback as new version | ✓ releases | ✓ | git | ✓ |
| Rollout with auto-pause on consumer rejection | gray by IP/tag | alarm-based | ✗ | ✓ (v3) |
| Secrets as references only, test-enforced | ✗ | separate service | Vault backend | ✓ |

## 5. Non-goals

- A secrets manager (a dedicated secrets manager's territory). Secrets are references only.
- Feature-flag targeting or experimentation (Unleash/LaunchDarkly).
- A configuration language or artifact generator (the territory of a separate build-time configuration language, ADR-001).
- Kubernetes manifest management / GitOps reconciliation (ConfigHub Inc., Flux, Argo).
- Service discovery or a generic KV store (Consul, etcd). Anti-clone rule: not "another etcd".
- Hosted multi-organization SaaS. One installation = one organization, and projects isolate.
- Exactly-once delivery claims.

## 6. Evaluation (the owner's scoring rubric)

| Dimension | Score | Reasoning |
|---|---|---|
| Novelty | 6 | An uncovered *combination* (consumer-declared schemas + compatibility gating + applied/confirmed adoption, self-hosted), not a new primitive |
| Usefulness | 7 | The owner runs ≥ 4 self-hosted services configured by `.env` + restart; an internal NestJS API is a concrete dogfood consumer. **Thinnest margin: recorded.** |
| Engineering depth | 8 | Delivery semantics, per-consumer state machines, schema compatibility, atomic SDK apply, rollout control |
| Learning value | 8 | Distributed-systems failure modes (partition, duplicates, stale consumers), canonicalization, rollout control |
| Reusability | 6 | The compatibility engine and the consumer-ack protocol are reusable (by the owner's planned configuration-language, drift and deployment-risk tools) |
| Difficulty | 8 | High: four major releases including dashboard and two SDKs |
| Feasibility | 6 | Large but comparable to what the owner's earlier Rust projects shipped; it depends on scope discipline (§8) |
| Long-term potential | 7 | Rollouts, HA, more SDKs, edges to the planned configuration language and drift detector |
| Open-source potential | 6 | Crowded space and a **name collision** (research §2.3) |
| Ecosystem value | 7 | configuration-language producer, drift signal, deployment-risk signal, secrets-manager provider, backup tool |
| **Average** | **6.9** | Gate: avg ≥ 6.5 ✓, Usefulness ≥ 7 ✓ (thin), Feasibility ≥ 6 ✓ (thin) |

Anti-clone check: not a CRUD app or "another etcd/Consul". The value is the lifecycle and
adoption model, not storage. It passes on the condition that the scope stays narrowed (§5 non-goals).

## 7. Verdict

**BUILD, with a narrowed scope.** The margin on Usefulness and Feasibility is thin, and it is
recorded here as an earlier project's was. Conditions:

1. The distinctive core (consumer-declared schemas, compatibility gating, delivered/applied/confirmed
   adoption) ships in **v1/v2**, not v4. Without it ConfigHub is a smaller Apollo.
2. A distinct public name is chosen before the repository is made public (research §2.3).
3. Dogfooding on a real consumer (an internal API or one of the owner's servers) happens before v2.0.0.

## 8. MVP (v1.0.0) definition

**Acceptance scenario:** a developer defines a schema and a configuration, validates it (located
errors), publishes an immutable version, starts an application with the SDK that retrieves it, sees
the instance as APPLIED in the CLI and the dashboard, publishes a change that the app rejects (sees
REJECTED with the reason while the app keeps running on last-known-good), and rolls back as a new
version that every instance applies.

In scope: projects, applications, environments, schemas (versioned), validation, immutable
versions, semantic diff, rollback, consumer registration, long-poll distribution, RECEIVED/APPLIED/
REJECTED/FAILED reports, LKG in the SDKs (Rust, TypeScript), authentication (users, API tokens,
consumer tokens), roles, audit log, CLI, initial dashboard, SQLite storage, docs, CI, release.

Out of v1 (later releases): compatibility engine and CONFIRMED (v2), environment inheritance and
promotion (v2), rollouts and approvals (v3), HA, migration tooling and hash-chained audit (v4).

## 9. Risk register

| # | Risk | L | I | Mitigation | Owner decision? |
|---|---|---|---|---|---|
| R1 | Name collision with ConfigHub Inc. and confighub.readthedocs.io | H | H | Working name only; rename before public | **Yes** |
| R2 | Scope (4 majors + dashboard + 2 SDKs) exceeds realistic effort | H | H | Narrowed non-goals; each release must pass its acceptance criteria and is not inflated | — |
| R3 | Personal usefulness lower than scored | M | M | Dogfood gate before v2; owner confirms the consumer | Yes (consumer choice) |
| R4 | JSON Schema compatibility complexity | M | M | Exact document-vs-consumer-schema validation + restricted profile + *review* verdict | — |
| R5 | Delivery correctness bugs (lost or duplicate application) | M | H | Level-triggered model, idempotent reports, failure-injection tests (partition, restart, duplicate, reorder) | — |
| R6 | Secret leakage via values, logs, errors, audit | L | H | References only, literal rejected, redaction tests at every output boundary | — |
| R7 | SQLite single node = availability limit | M | M | SDK LKG tolerates server downtime; v4 HA evaluation with a revisit condition (ADR-004) | — |
| R8 | The planned configuration language or secrets manager never materializes | M | L | ConfigHub is fully standalone; edges are only declared | — |
| R9 | Docker absent locally: container image and integration tests can't run here | H | L | CI (GitHub-hosted Linux) builds and tests the image. Recorded honestly per run. | — |
| R10 | Dashboard quality bar ("not a generic admin template") | M | M | Workflow-first IA (research → publish → adoption), axe + Playwright | — |
