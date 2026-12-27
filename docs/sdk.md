# SDKs and the distribution protocol

Applications receive configuration through a small SDK: Rust (`crates/tallyset-sdk`) or
TypeScript for Node.js 20+ (`sdk/typescript`). Both implement the same behaviour on the same
protocol; another language needs about 200 lines.

## What an SDK does

1. **Register** the instance: `POST /dist/v1/register` with `instance_id` (stable per instance:
   host or pod name), the application's own version, the schema version it was built for, and
   labels (rollouts can select instances by label, such as `ring=canary` or `region=eu`).
2. **Long-poll** `GET /dist/v1/desired?instance=ID&have=VERSION_ID&wait=25`. The server answers
   200 with the version to run as soon as it differs from `have`, or 204 after `wait` seconds.
   During a rollout, "the version to run" is decided per instance; the SDK needs nothing extra.
3. For a new version, report `delivered`, then:
   - resolve `secret://provider/path` references **locally** (the server never sees secret values);
   - call the application's `apply`. If it fails, report `rejected` with the reason; the running
     configuration stays.
   - report `applied`, then call the optional health check `confirm`. If it passes, report
     `confirmed` and save the version to the last-known-good cache. If it fails, report `failed`
     and apply the previous configuration again.
4. On errors, retry with exponential backoff and jitter (0.5 s doubling to 30 s).

**Semantics to rely on**

- *Level-triggered:* the SDK always asks "what should I run, given what I have". A lost response
  or a restart costs one poll, never an update. After an outage the instance jumps straight to
  the newest version; intermediate versions may be skipped.
- *At-least-once:* `apply` can be called again with the same content (e.g. after a rollback to
  identical bytes the SDK skips `apply` and confirms). Make `apply` idempotent.
- *Monotonic reports:* duplicates are recorded as `duplicate`, late reports of an earlier stage as
  `ignored`; neither moves an instance backwards. Reports carry the version's content hash.
- *Offline start:* with a cache directory, the last confirmed version is applied before the
  watcher contacts the server, so the application starts even when Tallyset is down. The cache
  holds references, never resolved secrets, and is ignored if it was altered.

## Rust

```toml
[dependencies]
tallyset-sdk = { git = "https://github.com/bloopdex/tallyset", tag = "v4.0.0" }
```

```rust
use tallyset_sdk::{FileSecrets, Handler, Options, Watcher};

struct App { /* … */ }

impl Handler for App {
    fn apply(&mut self, doc: &serde_json::Value) -> Result<(), String> {
        self.reconfigure(doc).map_err(|e| e.to_string())    // Err → `rejected`
    }
    fn confirm(&mut self, _doc: &serde_json::Value) -> Result<(), String> {
        self.health_check()                                  // Err → `failed`, previous config re-applied
    }
}

let mut opts = Options::new("https://tallyset.internal:8470", token, hostname);
opts.app_version = Some(env!("CARGO_PKG_VERSION").into());
opts.schema_version = Some(3);
opts.cache_dir = Some("/var/cache/myapp".into());
opts.secrets.push(Box::new(FileSecrets("/run/secrets".into())));
let watcher = Watcher::start(opts, App::new());
// watcher.status() → running version, last state, last error, connected
```

A closure `|doc: &Value| -> Result<(), String>` is also a `Handler` (without a health check).
Secret providers: `EnvSecrets` (`secret://env/NAME`, on by default) and `FileSecrets(dir)`
(`secret://file/NAME`); implement `SecretResolver` for others (Vault, a cloud secret manager).

## TypeScript (Node.js 20+)

```ts
import { Watcher, fileSecrets, envSecrets } from "@tallyset/sdk";

const watcher = new Watcher(
  { server: "https://tallyset.internal:8470", token, instanceId: os.hostname(), cacheDir: "/var/cache/myapp",
    secrets: [envSecrets, fileSecrets("/run/secrets")], schemaVersion: 3 },
  {
    async apply(doc) { await app.reconfigure(doc); },   // throw → `rejected`
    async confirm() { await app.healthCheck(); },       // throw → `failed`, previous config re-applied
  },
);
await watcher.start();        // applies the cached version first, if any
// watcher.status(); await watcher.stop();
```

Install the tarball attached to each release (the package is not on the npm registry):
`npm install https://github.com/bloopdex/tallyset/releases/download/vX.Y.Z/tallyset-sdk-X.Y.Z.tgz`.
It loads with `import` and with `require`, so CommonJS applications (NestJS, Jest) can use it.

`schemaVersion` is the schema version this build was written against. Declare it: the server then
refuses to publish a document this build would reject, and names the instances concerned.
A worked integration in a NestJS service is described in
[examples/nestjs.md](examples/nestjs.md).

## Protocol reference

The OpenAPI document ([api/openapi.yaml](api/openapi.yaml), tag `distribution`) is the contract.
Adoption states: `pending` (implicit: a newer version exists) → `delivered` → `applied` →
`confirmed`; `rejected` and `failed` are terminal for that version.
