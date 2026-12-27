# ADR-005: Secrets are references; the server never resolves them

- Status: Accepted (2026-12-27; proposed in Phase 0, approved by the project owner with the mandate to build). Product name: Tallyset (ADR-007); annotations are `x-tallyset-*`.

## Problem
Configuration often includes credentials. ConfigHub is not a secrets manager (a dedicated secrets manager's role),
and secrets must never appear in logs, responses, errors, audit records, the dashboard or artifacts.

## Decision
Schema fields marked `"x-tallyset-secret": true` accept only `secret://<provider>/<path>` strings.
Literal values are rejected at validation, and the error names the path but never echoes the value.
The server stores and serves the reference only. SDKs resolve references locally through a
`SecretProvider` interface (built in: `env`, `file`; adapters for a secrets manager or Vault when those APIs
exist). Additionally, every logging and error path in the server prints document *shapes*, never
values, and tests scan logs, responses, audit rows and CLI output for planted canary values.

## Consequences
+ A compromised ConfigHub database leaks no secret values.
- Applications need SDK-side provider configuration.

## Revisit when
A secrets manager the owner uses publishes an API (then add the adapter), never to store values.
