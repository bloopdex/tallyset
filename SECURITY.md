# Security policy

## Reporting a vulnerability

Report privately through GitHub: **Security → Report a vulnerability** on
[bloopdex/tallyset](https://github.com/bloopdex/tallyset/security/advisories/new). Do not open a
public issue. You will get an answer within 7 days. Fixes are released as soon as they are ready,
with credit unless you prefer otherwise.

Supported versions: the latest release of the current major version.

## Security model in brief

The full model is in [docs/security.md](docs/security.md).

- **Secrets are references.** Fields marked `x-tallyset-secret` accept only `secret://` references;
  values are resolved inside the application by the SDK. The server never stores, resolves or logs
  secret values. Validation messages never contain document values.
- **Transport.** The server refuses plain HTTP on non-loopback addresses unless told that a
  TLS-terminating proxy is in front (`--allow-plaintext`).
- **People.** Passwords hashed with Argon2id; session cookies are `__Host-`, `HttpOnly`, `Secure`,
  `SameSite=Strict`, 12 hours; every state-changing request from a browser session needs a CSRF token;
  login attempts are rate limited per user and address.
- **Tokens.** API tokens (`tsp_…`) act as their user; consumer tokens (`tsc_…`) can only read the
  configuration of one application in one environment and report adoption. Tokens are stored as
  SHA-256 hashes, can expire, and can be revoked.
- **Authorization.** Roles per project; a user without access to a project gets "not found", so
  project names do not leak. Protected environments need the approver role.
- **Integrity.** Versions, schemas, adoption events and audit events are append-only. Adoption
  reports must carry the content hash of the version they report on.
- **Headers.** A strict Content-Security-Policy, `X-Frame-Options: DENY`, `nosniff`, `no-referrer`.
