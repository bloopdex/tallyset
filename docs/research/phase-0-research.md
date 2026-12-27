# ConfigHub — Phase 0 Research Record

Status: complete, awaiting owner approval (2026-12-27). No repository, no code: this is the
RESEARCH stage of the owner's project lifecycle.

Statements marked **[doc]** come from the cited documentation. **[secondary]** marks blogs and
source walkthroughs. **[inference]** is my analysis and has not been verified.

Lifecycle reference: the lifecycle document named in the brief does not exist; the owner's internal
project record defines the lifecycle stages used here (searched 2026-12-27).

---

## 1. Problem

An application's configuration is spread across `.env` files, YAML/JSON files, CI variables,
ConfigMaps, compose files and hand-edited server files. Each copy is changed independently, so the
same defects recur:

- the same value is duplicated and diverges per environment;
- an invalid value reaches production because nothing validates it before it is live;
- rollback means "remember what it was and type it again";
- there is no record of who changed what and why;
- a new value is published, but **nobody knows which running instances actually use it**. They may
  never have received it, received it and rejected it, or applied it and broken;
- a configuration change is made for a newer application version and breaks older instances that
  are still running (the config/code version skew problem).

The last two are the distinctive ones. Most tools stop at *published*. The question operators
actually ask during an incident is *"which instances are running which configuration, and did the
change work?"*

## 2. Existing solutions

| System | Model | Delivery | Validation / schema | Adoption visibility | Rollout | Deploy footprint |
|---|---|---|---|---|---|---|
| **Spring Cloud Config** | Git/Vault/JDBC-backed property server; `{application}/{profile}/{label}` | Client pull at startup; refresh via `/actuator/busrefresh` over Spring Cloud Bus (broker) [doc] | None beyond property binding | None: bus events are fire-and-forget [inference from doc] | None | JVM server + broker for push |
| **Consul KV** | Hierarchical KV with ModifyIndex | Blocking queries (`?index=&wait=`), consul-template default 60 s wait [doc] | None | None | None | Consul cluster |
| **etcd** | MVCC KV, revisions | gRPC watch from revision; compacted revision → `ErrCompacted`, client must relist [doc/secondary] | None | None | None | etcd cluster |
| **Apollo (Ctrip)** | App/cluster/namespace, releases, gray releases | HTTP long polling (304 after 60 s), 5 min fallback pull, local file cache [secondary] | Format only | **Instance list** per namespace: `InstanceConfig` stores the release key an instance *fetched* and the delivery time [secondary] | Gray release by IP/label [secondary] | Java services + MySQL |
| **Nacos** | dataId/group/namespace, MD5 as content version | 3.x: long-lived gRPC connection, push = change notification then re-query; legacy HTTP long poll on MD5 [doc] | Format only | **Listener query**: per-client MD5, gray/normal, push status [doc, Alibaba MSE] | Beta (IP) and tag gray rules [doc] | Java server + DB |
| **AWS AppConfig** | Application/environment/configuration profile, hosted versions | Agent / SDK polling | **Validators**: up to two per profile, JSON Schema **draft 4** or Lambda, run when a deployment starts [doc] | Deployment state, not per-instance | **Deployment strategies**: linear/exponential, bake time ≤ 1440 min, rollback on CloudWatch alarm [doc] | AWS only |
| **Azure App Configuration** | Labeled key-values, immutable **snapshots**, snapshot references | Provider refresh, request-driven; sentinel-key pattern for consistent reloads [doc] | None (feature flags have a schema) | None | Via feature-flag filters | Azure only |
| **Kubernetes ConfigMaps** | API object | Volume projection, eventually consistent: kubelet sync period + cache delay (~60–90 s typical); `subPath` mounts never update; env vars need a restart [doc/secondary] | None | None | Rolling a Deployment to a new ConfigMap | Kubernetes |
| **Unleash / LaunchDarkly** | Feature flags + targeting | LD: SSE streaming with polling fallback [doc]; Unleash: polling, Edge proxy | Flag variants typed | Unleash: SDK metrics and instance *last seen*, Edge status [doc] | Targeting/percentage | SaaS or self-hosted server |
| **Configu** | `.cfgu.json` schema per key + pluggable stores, export to dotenv/ConfigMap/Helm/tfvars, proxy for runtime [doc] | Proxy / export | Per-key types and constraints [doc] | None found | None found | CLI + stores |
| **ConfigHub Inc. (confighub.com)** | "Configuration as data": fully rendered (WET) config stored in a database with revisions, functions, `--where-data` queries, Flux bridge; Kubernetes-first [secondary: ITNEXT, The New Stack, KubeCon 2025] | GitOps reconcilers (Flux) | Functions | Not application-runtime focused [inference] | — | SaaS (preview in 2025) |
| **Facebook Configerator** (SOSP 2015) | Configs compiled from code, validators, code review, automated canary, distribution [paper] | Internal (Zeus) | Developer-provided validators run by the config compiler | Canary health | Staged canary (~10 min) | Internal only |
| **OpAMP** (OpenTelemetry) | Protocol: server offers `RemoteConfig` + hash, agent reports `RemoteConfigStatus` **UNSET / APPLYING / APPLIED / FAILED** with hash, `EffectiveConfig` separately [doc/secondary] | WebSocket or HTTP polling | Agent-specific | **Yes: per-agent applied/failed by hash** | Server-defined | Telemetry agents only |

### 2.1 What the landscape proves

1. **Delivery is solved.** Long polling (Apollo, Consul, Nacos legacy), watches (etcd), SSE
   (LaunchDarkly) and gRPC streams (Nacos 3) are all mature. ConfigHub should reuse the simplest
   proven pattern, not invent one.
2. **"Delivered" is widely confused with "applied".** Apollo records which release an instance
   *fetched*. Nacos records *push status*. Neither knows whether the application accepted the value.
   OpAMP is the only design found with explicit APPLIED/FAILED by hash, and its practitioners already
   report that APPLIED does not prove the new config is healthy [secondary]. That distinction,
   delivered vs applied vs confirmed healthy, is the core of ConfigHub's lifecycle (§3.5).
3. **Schema validation exists only in cloud services.** AppConfig validates (JSON Schema draft 4
   or Lambda). Self-hosted servers (Apollo, Nacos, Spring Cloud Config, Consul) validate format at
   most.
4. **No tool found evaluates a change against what running consumers require.** AppConfig validates
   against *one* profile schema. Confluent Schema Registry has BACKWARD/FORWARD/FULL(+TRANSITIVE)
   compatibility for event schemas [doc], but it checks schema against schema, not a concrete
   configuration document against the schema each live consumer was built with. This is exactly
   the gap an API contract checker fills for APIs ("who is affected"), applied to configuration.
5. **Rollback is "publish the old thing again" everywhere.** Azure's immutable snapshots and Apollo
   releases are the cleanest models. History is never rewritten.

### 2.2 The defensible gap

> A self-hosted, single-binary runtime configuration service in which every version is a
> **validated, immutable, content-addressed artifact**; every consumer **declares the schema it
> was built against**; publication is gated by a **deterministic, explainable compatibility report
> against the live consumer population**; and adoption is tracked as a **per-consumer state
> machine that keeps delivered, applied and confirmed separate**, so that "which instances run
> what, and which refused it and why" has an exact answer.

Each ingredient exists somewhere (validators in AppConfig, instance views in Apollo/Nacos,
applied-by-hash in OpAMP, compatibility modes in Schema Registry, immutability in Azure snapshots).
**The combination, self-hosted and lightweight, was not found** [inference; searched 2026-12-27].
Novelty is moderate (an uncovered combination, not a new primitive), and the evaluation scores it
that way (product.md §6).

### 2.3 Naming collision: blocking for a public release

"ConfigHub" is **already used in the same product category**:

- **ConfigHub Inc.** (founded July 2024; CEO Alexis Richardson, CTO Brian Grant, the original
  Kubernetes lead architect). Raised $4M on 2025-03-26 (TechCrunch, SiliconANGLE). Configuration
  management product, talk at KubeCon NA 2025. [secondary]
- An older **ConfigHub** configuration platform with docs at `confighub.readthedocs.io`, versions up
  to v1.6, and Java/Python APIs. [doc]

A public `bloopdex/confighub` would sit next to a funded company's product in the exact category.
Precedent in the owner's other projects: one stayed private until a rename, and another was renamed
with its repository keeping the intake name. **Recommendation:** keep
*ConfigHub* as the working name for code and private development, and pick a distinct product name
before the repository goes public. A name search and clearance would be a short task after approval.
This is an owner decision.

---

## 3. The hard problems: findings and the position taken

| # | Problem | Finding | Position for ConfigHub |
|---|---|---|---|
| 1 | Schema evolution | General JSON Schema compatibility is subsumption, which is hard. CUE does subsumption but its tooling gives only yes/no, and open structs behave oddly (Grafana Thema) [doc/secondary]. | Two checks. **(a) Exact:** validate the *concrete document* against every schema version a live consumer declares. Decidable, no subsumption needed. **(b) Explanatory:** a structural schema diff over a restricted **schema profile** (closed objects, type, enum, required, bounds, pattern, default, deprecated). Keywords outside the profile yield a *review* verdict, never a silent pass (the three-verdict rule of an earlier API contract checker). |
| 2 | Immutable versioning | Azure snapshots: create/archive only. Apollo releases are immutable rows. | A version = canonical JSON bytes + SHA-256 + schema version + parent + author + message + timestamp. Insert-only table, no UPDATE path in code; integrity re-verified on read. |
| 3 | Compatibility analysis | Schema Registry modes are schema-vs-schema [doc]. | Per-consumer verdicts: compatible / incompatible (with field paths and reason) / review. Deterministic and reproducible from the stored inputs. |
| 4 | Reliable delivery | Edge-triggered notifications lose events (etcd compaction forces a relist [doc]; Nacos push is only a hint to re-query [doc]). | **Level-triggered**: the consumer asks "desired version for me, given I have X?". No event log to compact, no missed-event class. Long poll with a fallback interval (the Apollo/Consul pattern). |
| 5 | Consumer acknowledgment | OpAMP: APPLYING/APPLIED/FAILED + hash [doc]. | Reports carry `(version_id, content_hash, state, reason, seq)`. States are monotone per (consumer, version), and duplicates are idempotent. |
| 6 | Missed updates | — | Impossible by construction under the level-triggered model. A consumer that was offline converges on its next request to the *current* desired version and skips the intermediates. |
| 7 | Duplicate delivery | — | Delivery is at-least-once. Applying is idempotent by content hash, so the SDK no-ops if the hash is already active. Reports are idempotent. **Exactly-once is not claimed.** |
| 8 | Offline consumers | Apollo/LD keep a local cache [secondary/doc]. | The SDK persists the last-known-good version (document + hash + schema) atomically and starts from it if the server is unreachable. The server marks consumers STALE after a configurable silence. |
| 9 | Last-known-good | — | LKG = the last version that reached APPLIED *and* passed the SDK's local validation. A failed apply reverts to LKG and reports FAILED with the reason. |
| 10 | Atomic application | K8s volumes swap via symlink [secondary]; env vars cannot change. | The SDK validates the whole document, then swaps one immutable snapshot reference. Readers never see a half-applied config. The application callback can veto, which produces REJECTED. |
| 11 | Environment inheritance | The planned configuration language uses base → staging → prod. | Base document + per-environment overlay merged by **JSON Merge Patch (RFC 7396)**, a standard with explicit semantics (objects merge, arrays replace, null deletes). The published artifact is fully resolved, and provenance is recorded per field. |
| 12 | Environment promotion | "Never blindly copy environment-specific values." | Schema annotation `x-confighub-scope: environment` marks fields that are never promoted. Promotion takes the source environment's shared fields and keeps the target's environment fields, and is validated and diffed before it becomes a draft. |
| 13 | Drift | — | Three kinds. *Adoption drift:* consumer applied ≠ desired for longer than N. *Effective drift:* consumer-reported effective hash ≠ applied hash (local overrides). *Environment drift:* shared fields differ between environments. |
| 14 | Concurrent editing | — | Drafts carry a base version. Publish is compare-and-swap on the environment head; a loser gets 409 with the current head. |
| 15 | Rollback semantics | — | Rollback publishes a **new** version whose content equals an older one (`rollback_of` recorded). History is never rewound, and consumers converge as for any version. |
| 16 | Controlled rollout | AppConfig: linear/exponential + bake + alarm rollback [doc]. | v3. The desired-version assignment per consumer follows a rollout: consumer groups, deterministic hash-bucket percentages, schedule, manual gates. **Auto-pause on consumer REJECTED/FAILED rate** uses ConfigHub's own adoption data, with no external alarm system needed. |
| 17 | AuthN/AuthZ | The owner's earlier Rust servers: Argon2id, `__Host-` cookie, CSRF, roles. | Reuse that proven pattern: users with Argon2id and sessions; hashed, scoped, expiring, rotatable API tokens; consumer credentials scoped to (project, application, environment) with read-desired + report only. |
| 18 | Multi-tenant isolation | — | One organization per installation. The **project** is the isolation boundary, and every query is scoped by project id (tested by cross-project access tests). Hosted multi-org SaaS is a non-goal. |
| 19 | Secrets separation | The planned configuration language: references only. | Schema-declared secret fields accept only `secret://<provider>/<path>` references. Literal values are rejected at validation. The server never resolves secrets, and the SDK resolves them locally through a provider interface. |
| 20 | Auditability | — | Append-only audit log for every state change (actor, action, target, before/after hashes, never values of secret-marked fields). From v4: hash-chained for tamper evidence. |

### 3.1 Delivery transport comparison

| Transport | Proxies/LBs | Server cost | Latency | Fit |
|---|---|---|---|---|
| Polling | Trivial | Requests ∝ consumers/interval | Interval | Fallback |
| **Long polling** | Works through HTTP/1.1 proxies | One parked request per consumer | ≈ immediate | **v1 primary**: proven by Apollo/Consul, works with plain HTTP clients in any language |
| SSE | Needs proxy buffering off; `Last-Event-ID` resume (WHATWG HTML spec) | One stream per consumer | Immediate | v3 candidate if measurements show long-poll cost matters |
| WebSockets | Upgrade support needed | Bidirectional state | Immediate | Not justified: reports are rare, request-scoped POSTs |

Under the level-triggered model, the transport only changes *how quickly* a consumer asks again, never
*what* it converges to. The transport can therefore change later without changing semantics.

### 3.2 Schema foundation evaluation

| Option | Pros | Cons | Verdict |
|---|---|---|---|
| **JSON Schema 2020-12** (restricted profile for compatibility) | Standard, language-neutral, editor support, the planned configuration language already targets JSON Schema output, mature Rust validator (`jsonschema` crate: 2020-12, instance paths on errors, compile-once reuse [doc]) | Full-spec compatibility is hard → solved by the profile + exact document-vs-consumer-schema validation | **Chosen** |
| CUE | Unification, subsumption-based compatibility [doc] | Go-only implementation, yes/no compatibility output, a second language for users to learn | Rejected (interop: a CUE user can export JSON Schema [doc]) |
| Protocol Buffers | Strong evolution rules | Built for wire messages, awkward for human-edited config, no constraints (ranges/patterns) without plugins | Rejected |
| Custom DSL | Full control | That is the configuration language's job (ADR-001) | Rejected |

Formats: documents are accepted as JSON, YAML (duplicate keys rejected, as an earlier project's YAML ADR
does) and TOML, and normalized to canonical JSON (sorted keys, RFC 8785-style serialization) before
hashing. Justification: the hash must not depend on the input syntax.

---

## 4. Technology evaluation

| Concern | Candidates | Choice | Why |
|---|---|---|---|
| Server + CLI language | Rust, Go, Kotlin, TypeScript | **Rust** | The owner's most-proven stack (several earlier Rust projects): static single binary, cargo-deny/vet supply chain, the axum + SQLite + Argon2 server pattern already shipped twice. Go is not installed on this machine. JVM/.NET are not installed. |
| HTTP | axum, actix | **axum** | Proven in an earlier project, tower middleware (limits, timeouts) |
| Storage | SQLite, PostgreSQL, embedded KV | **SQLite (WAL)** | The owner's "persistence minimal" principle. One file, simple to back up. PostgreSQL is revisited only if v4 HA evaluation demands it (ADR-004 revisit condition). |
| Validation | `jsonschema` crate | **jsonschema** | 2020-12, error paths, fast compile-once |
| Dashboard | React 19 + TS + Vite + Tailwind | **Same** | The stack of the owner's earlier dashboards |
| SDKs | Rust, TypeScript, Go, Python, Java | **Rust + TypeScript (Node)** | Rust: native, shares the core model. TypeScript: the designated dogfood consumer (an internal NestJS API). The protocol is plain HTTP+JSON with an OpenAPI contract, so other languages stay feasible without an SDK. |

## 5. Boundary with a planned build-time configuration language (summary; decision in ADR-001)

Inspected: the design notes of a planned sibling project, a build-time configuration language
("the language" below). **It is at the research stage: no repository, no code.** Design: a Go compiler-style typed DSL → deterministic artifacts (.env, compose, CI vars,
ConfigMaps) + JSON Schema output, environment inheritance, secret references, drift of *generated vs
live files*; "no daemon, no database, no runtime".

The two projects split cleanly along **build time vs run time**:

| | The language (designed) | ConfigHub (proposed) |
|---|---|---|
| Lifetime | Build/deploy time, files | Run time, versions in a service |
| Output | Generated files per target | Immutable versions served to live consumers |
| Drift | Generated vs on-disk files | Desired vs applied vs effective, per live consumer |
| State | None (plain files) | Database, consumers, audit |
| Authoring | Typed DSL | JSON/YAML/TOML documents + JSON Schema |

Options from the brief, evaluated:

1. *Independent platform*: yes, ConfigHub must work alone, because the language does not exist yet.
2. *Consume the language's definitions*: no. Parsing a DSL would duplicate its compiler.
3. *The language compiles artifacts ConfigHub publishes*: **yes, as a future producer edge.** A
   "config bundle" (resolved document + JSON Schema + provenance) published with
   `confighub config publish --bundle`.
4. *Shared formal schema*: **yes. JSON Schema (2020-12, ConfigHub profile) is the interchange.**
   The language already plans JSON Schema output, and secret reference syntax is aligned
   (`secret://…` ≈ its `vault:` references; the mapping is documented).
5. *Consolidate*: rejected. It would make the language a daemon (against its "no daemon, no database"
   philosophy), or make ConfigHub a compiler.
6. *Different abstraction*: considered "the language + a runtime agent" and rejected for the same reason.

The edge stays **declared, not activated** until the language defines its side of the contract.

## 6. Ecosystem integration assessment (genuine edges only)

| Project | State | Edge | Status |
|---|---|---|---|
| Build-time configuration language | Research stage | Producer of bundles; shared JSON Schema | Planned, both sides must define it |
| Environment drift detector | Research stage | It observes the runtime environment; ConfigHub knows desired config. Effective-hash drift is the shared signal | Planned |
| Deployment risk scorer | Research stage | Signal: "config change pending/rejected in target env", incompatible consumers | Planned |
| Secrets manager | Not started (no code, no docs, 2026-12-27) | Secret provider in the SDK's provider interface | Planned. The interface ships first, and its adapter comes once that manager defines an API. |
| Application-aware backup tool | Released | Backs up ConfigHub's SQLite file (sqlite backup API source), as it does for another project | Usable at v1 (documentation only) |
| API contract checker | Released | *Pattern reuse*: three-verdict classification, "who is affected" | No code dependency (Kotlin vs Rust) |
| Two other projects | Started 2026-12-27 | None found | — |

## 7. Sources

- Apollo: https://docsearch.algolia.com/mcp/docs/repo/apolloconfig/apollo, https://developer.cloud.tencent.com/article/1632349, https://developer.cloud.tencent.com/article/1632346, https://www.besthub.dev/articles/mastering-apollo-s-http-long-polling-a-deep-dive-into-distributed-config-centers-9f64a6e352ce
- Nacos: https://nacos.io/en/docs/next/manual/user/config/publish-query-listen/, https://nacos.io/en/docs/latest/manual/user/config/gray-release/, https://alibabacloud.com/help/en/mse/developer-reference/api-mse-2019-05-31-listlistenersbyconfig
- AWS AppConfig: https://docs.aws.amazon.com/appconfig/latest/userguide/appconfig-creating-configuration-and-profile-validators.html, https://docs.aws.amazon.com/appconfig/latest/userguide/appconfig-creating-deployment-strategy.html
- Azure App Configuration: https://learn.microsoft.com/azure/azure-app-configuration/concept-snapshots, https://learn.microsoft.com/azure/azure-app-configuration/concept-snapshot-references, https://learn.microsoft.com/azure/azure-app-configuration/howto-best-practices
- Spring Cloud Config: https://docs.spring.io/spring-cloud-config/reference/4.3/server/push-notifications-and-bus.html, https://docs.spring.io/spring-cloud-config/reference/server/environment-repository/git-backend.html
- Consul: https://developer.hashicorp.com/consul/api-docs/features/blocking, https://developer.hashicorp.com/consul/docs/reference/consul-template/configuration
- etcd: https://oneuptime.com/blog/post/2026-09-09-etcd-watch-recover-compacted-revision/view, https://github.com/kubernetes/kubernetes/issues/46705
- Kubernetes ConfigMaps: https://kubernetes.io/docs/concepts/configuration/configmap/, https://groups.google.com/g/kubernetes-sig-storage-bugs/c/obVbJCmp7Xk
- LaunchDarkly: https://launchdarkly.com/docs/home/getting-started/architecture, https://launchdarkly.com/blog/launchdarklys-evolution-from-polling-to-streaming/
- Unleash: https://docs.getunleash.io/concepts/enterprise-edge-observability, https://docs.getunleash.io/api/register-client-metrics
- Configu: https://docs.configu.com/introduction/concepts, https://www.github.com/configu/configu
- ConfigHub Inc.: https://techcrunch.com/2025/03/26/cloud-veterans-launch-confighub-to-fix-configuration-hell, https://siliconangle.com/2025/03/26/confighub-raises-4m-try-bring-order-chaotic-mass-configuration-files-prop-web/, https://itnext.io/introducing-confighub-b127736641c5, https://thenewstack.io/tech-veterans-new-approach-to-eliminate-configuration-hell/
- ConfigHub (readthedocs): https://confighub.readthedocs.io/en/v1.6/pages/primer.html
- Configerator: https://web.eecs.utk.edu/~qcao1/cs560/papers/holistic.pdf, https://blog.acolyer.org/2015/10/16/holistic-configuration-management-at-facebook/
- OpAMP: https://opentelemetry.io/docs/specs/opamp, https://pkg.go.dev/github.com/open-telemetry/opamp-go@v0.14.0/client/types, https://oneuptime.com/blog/post/2026-12-03-opamp-verify-applied-status-disk-config/view
- Confluent Schema Registry: https://docs.confluent.io/platform/current/schema-registry/fundamentals/schema-evolution.html
- CUE: https://cuelang.org/docs/concept/schema-definition-use-case/, https://www.github.com/grafana/thema/blob/main/FAQ.md
- Rust `jsonschema`: https://docs.rs/crate/jsonschema/0.50.0
- Standards: RFC 7396 (JSON Merge Patch), RFC 8785 (JSON Canonicalization Scheme), WHATWG HTML §9.2 (Server-Sent Events)
