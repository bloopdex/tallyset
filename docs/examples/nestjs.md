# Example: live limits in a NestJS service

This is how Tallyset was integrated into an internal NestJS API while dogfooding v2.0.0. The
service enforces per-plan campaign limits (how many campaigns a day, how many recipients). They
lived in `configuration.ts`, so changing one meant a redeploy. Now Tallyset delivers them while
the service runs. Everything else (database URL, keys, ports) stays in the environment.

**Status:** this ran in the service's own Jest suite against a real `tallyset` server: delivery,
a live change, a refused invalid document, and a refused incompatible one. It has not run in
production. After 4.0.0 the same four tests were run again against the released 4.0.0 server, with
the SDK they were written for (2.0.0) and with SDK 4.0.0, unchanged: all pass. SDK features
exercised: `Watcher` start, stop and status, the cache directory, applying and confirming, and
refusals at publish. Not exercised here: secret references, health checks after apply, rollouts.

## Schema

Only what the service can change while running goes in the document:

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["campaigns"],
  "properties": {
    "campaigns": {
      "type": "object", "additionalProperties": false, "required": ["limits"],
      "properties": {
        "limits": {
          "type": "object", "additionalProperties": false,
          "required": ["free_trial", "pro", "business"],
          "properties": {
            "free_trial": { "$ref": "#/$defs/limits" },
            "pro": { "$ref": "#/$defs/limits" },
            "business": { "$ref": "#/$defs/limits" }
          }
        }
      }
    }
  },
  "$defs": {
    "limits": {
      "type": "object", "additionalProperties": false,
      "required": ["maxPerDay", "maxRecipients", "schedulingAllowed", "retentionDays"],
      "properties": {
        "maxPerDay": { "type": "integer", "minimum": -1 },
        "maxRecipients": { "type": "integer", "minimum": 1 },
        "schedulingAllowed": { "type": "boolean" },
        "retentionDays": { "type": "integer", "minimum": -1 }
      }
    }
  }
}
```

## The module

The service read limits with `ConfigService.get('campaigns.limits')` on every request. Writing the
delivered values back with `ConfigService.set` makes them live without touching that code:

```ts
@Injectable()
export class TallysetService implements OnApplicationBootstrap, OnApplicationShutdown {
  private watcher: Watcher | null = null;
  constructor(private readonly config: ConfigService) {}

  async onApplicationBootstrap() {
    const { TALLYSET_SERVER: server, TALLYSET_CONSUMER_TOKEN: token } = process.env;
    if (!server || !token) return; // not configured: the limits in configuration.ts apply, as before
    this.watcher = new Watcher(
      { server, token, instanceId: process.env.TALLYSET_INSTANCE_ID || hostname(),
        schemaVersion: 1, cacheDir: process.env.TALLYSET_CACHE_DIR },
      {
        apply: (doc) => {
          const limits = (doc as RuntimeConfig).campaigns?.limits;
          const missing = ["free_trial", "pro", "business"].filter((p) => !limits?.[p]);
          if (missing.length) throw new Error(`campaign limits missing for plan(s): ${missing.join(", ")}`);
          this.config.set("campaigns.limits", limits);
        },
        confirm: (doc) => {
          const have = this.config.get("campaigns.limits");
          if (JSON.stringify(have) !== JSON.stringify((doc as RuntimeConfig).campaigns.limits))
            throw new Error("campaign limits did not take effect");
        },
      },
    );
    await this.watcher.start();
  }

  async onApplicationShutdown() { await this.watcher?.stop(); }
}
```

Register it in the root module. `schemaVersion` is the version of the schema file this build was
written against; raise it when the build starts relying on a newer schema.

## What the test checks

With a `tallyset` server started from the test (bootstrap, project, schema, first version, consumer
token):

1. The instance applies the first version and is reported `confirmed`; the business code sees it.
2. A new version raising one limit is confirmed and in effect in the running service, no restart.
3. A document missing a plan is refused at publish (`422`); nothing reaches the instance.
4. Schema 2 adds an `enterprise` plan. Publishing a document that uses it is refused (`409
   incompatible_consumers`), because the running build declared schema 1, which does not allow
   it; the response names the instance.

## What dogfooding changed in Tallyset

- The TypeScript SDK was ESM-only: Jest, and `require` in a CommonJS application, could not load
  it. It now ships a CommonJS build too, with a test for both entry points.
- An incompatible-consumer refusal said how many instances, not which. It now names them (up to 20).
- The SDK is attached to each release as an npm tarball, since it is not on the npm registry.

## Notes

- `ConfigService.set` also writes `process.env["campaigns.limits"]` as a string; `get` reads the
  internal value first, so the service is unaffected, but do not read that variable.
- Settings read once at startup (HTTP client timeouts, module options) do not belong in the
  document unless the code re-reads them.
