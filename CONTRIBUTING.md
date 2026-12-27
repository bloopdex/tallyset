# Contributing

Thank you for helping. Small, focused pull requests are easiest to review.

## Build and test

Requirements: Rust (stable, 1.89 or newer) and, for the dashboard and the TypeScript SDK, Node.js 22
or newer.

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check            # optional locally; CI runs it

cd web && npm ci && npm run lint && npm run typecheck && npm test && npm run build && npx playwright test
cd sdk/typescript && npm ci && npm test
```

The tests start real servers on loopback ports with temporary SQLite databases; nothing is mocked
at the HTTP layer.

## Rules the code follows

- **Immutable tables stay immutable.** `versions`, `schema_versions`, `audit_events` and
  `adoption_events` are append-only; `tests/immutability.rs` fails the build otherwise.
- **Migrations are forward-only.** Never edit a released migration; add a new file and append it
  to `MIGRATIONS` in `crates/tallyset-server/src/db.rs`.
- **No secret values anywhere.** Diagnostics are built from the schema, never from document values.
  Tests plant canary values and check that responses, logs, caches and audit records never contain them.
- **Errors are for people.** Say what happened and what to do next.
- Decisions that change the architecture get an ADR in `docs/adr/`.

## Commits and pull requests

- One logical change per commit, with a message that says why.
- Add a line under "Unreleased" in `CHANGELOG.md` for user-visible changes.
- Fill in the pull request template, including how you tested.

By contributing, you agree that your contributions are licensed under the Apache License 2.0.
