# API stability and deprecation policy

From 4.0.0, these are Tallyset's public interfaces, and this is what may change between releases.
Versions follow [Semantic Versioning](https://semver.org/): a breaking change to anything below
needs a new major version, announced in the changelog under "Upgrading from …".

## What is stable

| Interface | Stable | Not covered |
|---|---|---|
| **Distribution protocol** (`/dist/v1`: register, desired, report) | Request and response fields, status codes, the meaning of `have` and `wait`, adoption states. SDKs from any 2.x or later release keep working with any later server of the same protocol version. | Timing (how soon a long poll answers), rate-limit numbers. |
| **Management API** (`/api/v1`, [openapi.yaml](openapi.yaml)) | Paths, methods, documented fields, error `code` values, status codes. | Error `message` text (written for people; match on `code`), field order, undocumented fields. |
| **CLI** | Command and flag names, exit codes (see [cli.md](../cli.md#exit-codes)), `-o json` output fields. | Text output (`-o text`), which is for people. |
| **Schema annotations** | `x-tallyset-secret`, `x-tallyset-scope`, and the JSON Schema 2020-12 profile in ADR-002. | Which changes the compatibility analysis can prove compatible (it may learn more keywords; something reported as *review* may later be reported precisely). |
| **Data directory** | A newer release opens and migrates a database written by any earlier release (tested from every release since 1.0.0, `scripts/upgrade-test.sh`). | Downgrades: an older release refuses a newer database. Restore the automatic pre-migration backup instead. |
| **Metrics** | Names and labels of documented metrics. | Undocumented metrics. |
| **SDKs** (Rust `tallyset-sdk`, TypeScript `@tallyset/sdk`) | Public functions and types, as documented in sdk.md. | Internal modules, log text. |

Adding fields, endpoints, commands, flags, error codes or metrics is not breaking. Clients must
ignore fields they do not know.

## Deprecation

1. A deprecated field, endpoint, flag or behavior is marked in the changelog under "Deprecated",
   in the OpenAPI document (`deprecated: true`) or the CLI help, with its replacement.
2. It keeps working for the rest of that major version, and at least six months.
3. It is removed only in a major release, listed under "Removed" with the upgrade path.

A security fix may change behavior sooner when keeping it would leave users exposed; the
changelog says so and why.

## Versions of the protocol

`/api/v1` and `/dist/v1` carry their version in the path. A future incompatible protocol would be
served as `/v2` beside `/v1` for at least one major release, so servers and SDKs can be upgraded in
either order.
