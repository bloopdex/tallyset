# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Server: projects, applications, environments, members with roles; JSON Schema 2020-12 schemas
  with `x-tallyset-secret` and `x-tallyset-scope`; strict JSON/YAML/TOML parsing; immutable,
  content-addressed versions; publish as compare-and-swap; rollback as a new version; diffs with
  secret masking; audit log.
- Distribution plane: consumer registration, long-poll delivery, adoption reports
  (`pending`, `delivered`, `applied`, `confirmed`, `rejected`, `failed`), idempotent and monotonic,
  hash-checked; stale detection; per-consumer history.
- Security: Argon2id passwords, `__Host-` session cookies with CSRF tokens, scoped API and consumer
  tokens stored as hashes, per-address rate limit, login throttling, security headers, plain-HTTP
  refusal off loopback.
- `tallyset` CLI: `serve`, `admin bootstrap|token|backup`, `login`, project, app, env, schema,
  config, consumers, status, token, user and audit commands, with `--output json` and documented exit codes.
- Rust SDK: background watcher, local secret resolution (environment and file providers),
  last-known-good cache, revert when the health check fails.
