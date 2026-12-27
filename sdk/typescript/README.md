# @tallyset/sdk

TypeScript SDK for [Tallyset](https://github.com/bloopdex/tallyset) (Node.js 20+): receive typed
runtime configuration and report, per instance, whether it was delivered, applied, confirmed,
rejected or failed.

```ts
import { Watcher, envSecrets, fileSecrets } from "@tallyset/sdk";

const watcher = new Watcher(
  { server: "https://tallyset.internal:8470", token: process.env.TALLYSET_CONSUMER_TOKEN!, instanceId: os.hostname(),
    cacheDir: "/var/cache/myapp", secrets: [envSecrets, fileSecrets("/run/secrets")] },
  {
    async apply(doc) { await app.reconfigure(doc); },  // throw → reported as `rejected`
    async confirm() { await app.healthCheck(); },      // throw → `failed`; the previous configuration is re-applied
  },
);
await watcher.start();
```

Not yet published to npm; install from a release or the repository (`npm run build`, then depend
on the folder). Behaviour and protocol: [docs/sdk.md](../../docs/sdk.md).

License: Apache-2.0.
