# Testing

Everything below runs in CI on every push and pull request (Linux and Windows for Rust).

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cd web && npm ci && npm run lint && npm run typecheck && npm test && npm run build && npx playwright test
cd sdk/typescript && npm ci && npm run typecheck && npm test
```

The web end-to-end tests and the TypeScript SDK tests start the real `tallyset` binary
(`cargo build -p tallyset-cli` first).

## Layers

| Layer | Where | What |
|---|---|---|
| Unit | `crates/*/src` (`#[cfg(test)]`) | Canonical form and hashing, YAML/TOML parsing and duplicate keys, schema keywords, secret-reference syntax, diff and masking, the adoption state machine, password and token hashing, migrations (backup first, a failing migration changes nothing), refusal of corrupt or newer databases, verified backup and restore, schema compatibility rules, promotion, rate limiter. |
| Integration (HTTP) | `crates/tallyset-server/tests/api.rs`, `compat.rs`, `rollout.rs` | The server in-process on a real socket and a temporary database; every scenario below. |
| Contract | `crates/tallyset-server/tests/openapi.rs` | Every operation in `docs/api/openapi.yaml` is routed and every route is documented. |
| Invariant | `crates/tallyset-server/tests/immutability.rs` | No code path updates or deletes history; the database refuses to. |
| CLI end to end | `crates/tallyset-cli/tests/cli.rs` | The binary: bootstrap, serve, the operator workflow, exit codes, schema check, promotion, doctor, rollouts (start, wait, pause, abort), a second server on one data directory refused, server log contains no secrets. |
| SDK | `crates/tallyset-sdk/tests/watcher.rs`, `sdk/typescript/test` | Against a real server: apply, confirm, reject, failed health check and revert, secrets, offline start from cache, server restart, a canary rollout rolled back. |
| Dashboard unit | `web/src/*.test.tsx` | Components (Vitest, Testing Library). |
| Dashboard end to end | `web/e2e` | Playwright on Chromium against the real binary: sign-in, publish, conflicts, consumer detail, rollback, rollouts, tokens, keyboard use, and axe WCAG 2.1 AA checks on every page, in the light and the dark color scheme ([accessibility](accessibility.md)). |
| Hostile input | `crates/tallyset-core/tests/robustness.rs` | Deep nesting (100,000 levels) in JSON, YAML and TOML, billion-laughs aliases, duplicate keys, oversized and non-UTF-8 input, NaN and overflowing numbers; property tests (random bytes, near-valid documents, random schemas) never panic and round-trip; schemas never fetch remote or local references; backtracking patterns finish in under a second. |
| Corpus | `crates/tallyset-core/tests/corpus.rs`, `tests/fixtures` | Real-shaped documents in every format against one schema: valid ones pass, each invalid one fails at exactly the pointers its `.expect` file lists, and no message repeats a value. |
| Fuzzing | `fuzz/` (cargo-fuzz, CI job `fuzz`) | Document parsing (JSON, YAML, TOML) and schema compilation plus validation, two minutes per target on every push; a crash uploads its input. |
| Upgrade | `scripts/upgrade-test.sh` (CI job `upgrade`) | Each released binary writes data; the new binary opens it and everything is still there and works: versions, consumers, audit, publishing, rollouts, backups. |
| Connections | `crates/tallyset-server/tests/connections.rs` | The production connection loop with a 1 s limit: a silent connection, headers dripped slowly, an idle keep-alive connection, a body dripped slowly (`408`), a stalled TLS handshake, 200 idle connections (service unaffected, all released), a long poll outlasting the header limit, rate limits per client behind a trusted proxy. |
| Published release | `scripts/release-smoke.sh` (workflow `verify-release`) | The archive downloaded from the release, on Linux, macOS and Windows: checksum, exact contents, executable bit, version, start, dashboard, sign-in, a write, stop (orderly on Unix), database check, restart with the data intact. |
| Container image | `scripts/image-test.sh` (CI job `image`) | The image runs as a non-root user, refuses plain HTTP unless told, serves the dashboard and keeps data across a restart. |
| Retention | `crates/tallyset-server/tests/retention.rs`, `immutability.rs` | Pruning removes only adoption history older than the cutoff and instances gone since; the database refuses any other delete. |

## Failure scenarios

| Scenario | Test |
|---|---|
| Retrieved but never applied | `retrieved_but_never_applied_and_rejected_are_visible` |
| Applied, then the health check failed | SDK `rejection_and_failed_health_check_are_reported_and_reverted` |
| Rejected by the application | same, and the API test above |
| Consumer disconnects during an update, reconnects after several | `reconnect_after_several_updates_converges_to_latest` |
| Old version reported after a newer one | `old_version_reported_after_newer_does_not_move_running_back` |
| Duplicate reports | `reports_are_idempotent_monotonic_and_hash_checked` |
| Server restart mid-update | SDK `survives_a_server_restart_mid_rollout_and_converges`, `state_survives_a_restart` |
| Server unreachable at application start | SDK `starts_from_cache_when_server_is_down` |
| Two operators publishing at once | `two_operators_racing_one_wins_one_gets_a_conflict` (8 threads, exactly one wins) |
| Rollback | `rollback_publishes_a_new_version_with_old_content` |
| Invalid document with a literal secret | `invalid_documents_are_refused_without_echoing_values` |
| Publish a document a running instance would reject | `publishing_is_checked_against_the_schemas_running_consumers_declared` |
| Breaking schema change | `schema_changes_are_explained_and_checked_against_current_documents` |
| Promotion overwriting an environment-specific value | `promotion_carries_shared_fields_and_keeps_environment_ones` |
| Migration fails half way | `a_failed_migration_changes_nothing` |
| Restore from a corrupt file, or while a server runs | `restore_replaces_the_database_after_verifying_the_backup` |
| A rollout whose instances reject the version | `failures_roll_back_and_everyone_returns_to_the_baseline_content` |
| Publishing during a rollout | `pause_resume_advance_abort_and_nothing_else_publishes_meanwhile` |
| A database from 2.0 upgraded with rollouts | `a_schema_1_database_upgrades_to_rollouts_keeping_its_data` |
| Two servers on one data directory | `schema_checks_compatibility_and_promotion_through_the_binary` |

| Pruning history still needed | `pruning_removes_old_adoption_history_and_long_gone_instances_only`, `adoption_history_can_only_be_pruned_before_a_recorded_cutoff` |
| A binary from an older release left the data | `scripts/upgrade-test.sh` |

## Regressions

Every fixed bug gets a test that failed before the fix, named for the behavior rather than the
bug. The improvement log ([docs/project/improvement-log.md](project/improvement-log.md)) links each
finding to the change that fixed it. A test is never weakened or skipped to make CI pass; a test
that is wrong is corrected in its own commit, with the reason.

## Screenshots

`TALLYSET_SCREENSHOTS=1 npx playwright test` regenerates the images in `docs/images`.
