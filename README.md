# Tallyset

**Typed runtime configuration that tells you which instances actually run it.**

Tallyset is a self-hosted configuration server for teams that run many instances of their
applications. You publish a configuration document, validated against a JSON Schema; your
applications pick it up through a small SDK; and every instance reports how far it got with each
version:

| State | Meaning |
|---|---|
| `pending` | A newer version exists; this instance has not fetched it yet. |
| `delivered` | The instance received the version. |
| `applied` | The application switched to it. |
| `confirmed` | The application is healthy on it. |
| `rejected` | The application refused it (the reason is shown); the old configuration stays. |
| `failed` | It applied, then failed its health check; the SDK put the previous configuration back. |

So instead of "I pushed the change", you can answer: *which instances run which version, which
failed to adopt it, and why.*

## What it does

- **Schemas and validation.** JSON Schema 2020-12. Documents in JSON, YAML or TOML, checked
  strictly: duplicate keys are rejected, sizes and depth are limited. Diagnostics name the field and
  the rule, never the value.
- **Immutable versions.** Every publish is a new, content-addressed version (`sha256:…`). Publishing
  is a compare-and-swap, so two operators cannot overwrite each other. Rollback publishes an
  earlier version's content as a new version; history is never rewritten.
- **Secrets stay out.** Fields marked `"x-tallyset-secret": true` accept only references such as
  `secret://vault/db/password`. The SDK resolves them inside your application; the server never
  stores or sees secret values, and diffs mask references.
- **Delivery you can reason about.** Long polling, level-triggered: an instance asks for "what I
  should run, given what I have". It never misses an update, and after an outage it jumps straight
  to the newest version. Delivery is at-least-once, and applying must be idempotent.
- **Adoption tracking.** Reports are idempotent and monotonic (a late or duplicated report never
  moves an instance backwards) and carry the content hash, so an instance proves which bytes it holds.
- **Safe change.** Each schema change is classified compatible, review or breaking. Before a
  publish, the document is checked against the schema each running instance was built for; if any
  would reject it, the publish is refused and names them. Promotion between environments keeps
  environment-specific values. `tallyset doctor` diagnoses a setup end to end.
- **Progressive rollouts.** Give a version to 5%, then 25%, … of instances (optionally only those
  with given labels), hold each step, and advance on confirmations; too many rejections or failed
  health checks roll everyone back automatically. Pause, resume, advance, abort, scheduled starts,
  and approval by a second person in protected environments.
- **Access control.** Users with roles per project (viewer, maintainer, approver, owner); protected
  environments need an approver; scoped tokens for automation and for applications; audit log of
  every change.
- **One binary, one file.** Rust server with SQLite. A backup is taken automatically before any
  schema migration; `tallyset admin backup` copies a running database and verifies the copy, and
  `tallyset admin restore` verifies before replacing anything. Adoption history can be pruned
  after a retention period; the audit log exports as JSON Lines.
- **Runs anywhere.** Archives for Linux, Windows and macOS, and a non-root container image
  (`ghcr.io/bloopdex/tallyset`). Every page of the dashboard is checked against WCAG 2.1 AA.

Out of scope, on purpose: feature flags and experiments, secret storage, building configuration
from code (that is a build-time tool's job; Tallyset takes the JSON Schema it produces), and service
discovery.

## Install

Download the archive for Linux x86-64, Windows x86-64 or macOS arm64 from
[Releases](https://github.com/bloopdex/tallyset/releases) and check it against `SHA256SUMS`, or run
the container image `ghcr.io/bloopdex/tallyset`. Details, including provenance checks:
[docs/operations.md](docs/operations.md#install).

## Quick start

```sh
# 1. Create an administrator and start the server (plain HTTP is allowed on loopback only).
TALLYSET_PASSWORD='choose a long password' tallyset admin bootstrap --data ./data
tallyset serve --data ./data --web ./web               # the archive's web/ (web/dist from source); TLS: --tls-cert/--tls-key

# 2. Sign in and set up an application.
export TALLYSET_SERVER=http://127.0.0.1:8470
export TALLYSET_TOKEN=$(TALLYSET_PASSWORD='choose a long password' tallyset login -u admin)
tallyset project create shop
tallyset app create -p shop checkout
tallyset schema push -p shop -a checkout schema.yaml -m "first schema"

# 3. Publish, and watch it land.
tallyset config publish -p shop -a checkout -e production config.yaml -m "raise timeout" --expect-seq 0
tallyset token consumer -p shop -a checkout -e production --name fleet   # give this to the app
tallyset consumers -p shop -a checkout -e production
```

In the application (Rust):

```rust
use tallyset_sdk::{Options, Watcher};

let opts = Options::new("https://tallyset.internal", consumer_token, hostname);
let watcher = Watcher::start(opts, |doc: &serde_json::Value| {
    settings.reload(doc).map_err(|e| e.to_string())   // Err → reported as `rejected`
});
```

TypeScript: see [`sdk/typescript`](sdk/typescript). Protocol: [docs/sdk.md](docs/sdk.md).

## Documentation

[docs/index.md](docs/index.md) lists everything: operations, CLI, API (OpenAPI), SDKs, architecture,
security, testing, decisions (ADRs) and the roadmap.

## Status

Current release: 4.0.1. Maintenance: security and defect fixes under the [maintenance policy](docs/maintenance.md) and the [stability policy](docs/api/stability.md). See [CHANGELOG.md](CHANGELOG.md) and
the [roadmap](docs/roadmap.md).

## License

Apache-2.0. See [LICENSE](LICENSE).
