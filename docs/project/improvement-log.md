# Improvement log

After each milestone the work is reviewed: by a fresh reviewer who did not write the code, against
the measurements, and against the mandate. Each finding is fixed before the release or deferred
with a reason. Newest first.

## v4.0.1: Post-release review (2026-12-27)

**How it was reviewed**
- A second independent security review, of the released 4.0.0 code, by a reviewer who had not
  written it: authentication, token revocation, recovery, proxies, rate limits, instance limits,
  redaction, backup and restore, audit export, SQL, connections, workflows, the image, and
  dependencies (`cargo audit`: 0 advisories in 299 crates; `npm audit --omit=dev`: 0 in the
  dashboard and the SDK).
- New tests of the real connection loop, which until then had been checked only by reading
  hyper's source.
- Each published 4.0.0 archive run on its own platform from the public download.
- The dogfooding integration test re-run against the released 4.0.0 server, with the SDK it was
  written for (2.0.0) and with SDK 4.0.0: 4 of 4 tests pass with each.

| # | Finding | Source | Outcome |
|---|---|---|---|
| 1 | A request body sent one byte at a time held a connection for ever; only headers had a limit. | Connection tests | **Fixed.** A request, body included, has 90 s (`408`). Test: `a_body_dripped_slowly_is_cut_off`. |
| 2 | An IPv6 client could pick a new address per request and escape the request and login limits. Medium. | Review | **Fixed.** Limits count an IPv6 /64 as one client. Test: `an_ipv6_client_is_its_64`. |
| 3 | `--max-instances` bounds live instances only: a stolen consumer token can keep inventing instances that go stale, at the request-rate limit, and each registration adds an audit row. `docs/security.md` said it "cannot flood the database". Medium. | Review | **Documented**, not changed: the rows are visible (`consumer.registered`), the response is revoking the token, and capping stale instances would refuse fleets whose instance names change on every deploy. |
| 4 | Consumer tokens are not revoked with the API token or the user that minted them. Low to medium. | Review | **Documented**, not changed: they are an environment's credentials, and revoking them would cut running instances off. `docs/security.md` says how to find and revoke them after a compromise. |
| 5 | `--trusted-proxy` did not match an IPv4-mapped peer (dual-stack listener). Low. | Review | **Fixed.** Addresses are compared in canonical form. Test: `only_a_trusted_proxy_names_the_client`. |
| 6 | A backup was readable by other local users between `VACUUM INTO` and `chmod`. Low. | Review | **Fixed.** Created 0600 before writing. Test: `backup_refuses_to_overwrite` checks the mode on Unix. |
| 7 | No limit on the number of open connections. Low. | Review | **Documented.** Every connection is limited in time; the number is left to the reverse proxy and the file-descriptor limit, since a fleet's long polls legitimately need one connection per instance ([operations](../operations.md#behind-a-reverse-proxy)). |
| 8 | Release archives had checksums but no provenance. Low. | Review | **Fixed** for 4.0.1 on: signed build provenance for archives, SDK tarball and image. |
| 9 | The CLI's plain-HTTP warning treated `http://127.0.0.1@host` as loopback. Informational. | Review | **Fixed.** The host is parsed. Test: `only_a_loopback_host_counts_as_loopback`. |
| 10 | A restore checks integrity, not authenticity. Informational. | Review | **Documented** in `docs/security.md`. |
| 11 | Public documents named private projects. | Privacy review | **Fixed** in the current documents; still present in the history before 4.0.1 ([post-release audit](post-release-audit-4.0.0.md)). |

## v4.0.0: Hardening (2026-12-27)

**How it was reviewed**
- An independent security review of the whole server: authorization on every route, sessions,
  CSRF, tokens, SQL construction, rollouts, retention, audit export, backup and restore,
  serving, the image, and the dashboard's rendering of server data. The reviewer read the code and
  had not written it.
- Hostile-input and property tests, a corpus, and coverage-guided fuzzing of every parser and of
  the schema code.
- Upgrades from every earlier release's binary, the container image, and every dashboard page in
  both color schemes against WCAG 2.1 AA.

| # | Finding | Source | Outcome |
|---|---|---|---|
| 1 | Password hashing had no limit on how many ran at once. Each takes about 19 MiB, so a burst of logins (allowed by the rate limit from a few addresses) could exhaust a small host's memory without an account. | Security review (medium) | **Fixed.** At most two hashes per CPU at a time; a request that waits more than five seconds gets 429. |
| 2 | Behind a reverse proxy, the login limits saw the proxy's address for everyone: ten wrong passwords for `admin` from anywhere locked every administrator out of the dashboard. | Security review (medium) | **Fixed.** `--trusted-proxy IP`: from those addresses, the last `X-Forwarded-For` entry is the client, for rate limits, login limits and logs. Unit test `only_a_trusted_proxy_names_the_client`; operations guide updated. |
| 3 | A consumer token could register any number of invented instances: a database flood, slow dashboards, and skewed rollout health. | Security review (medium) | **Fixed** for the flood: `--max-instances` (default 10,000 live instances per environment), 409 `instance_limit`. Test: `a_consumer_token_cannot_flood_an_environment_with_instances`. **Accepted and documented** for rollout health: reports are believed, so consumer tokens for a protected environment are now minted and revoked by approvers only (#9). |
| 4 | Neither listener limited how long a client may take to send headers, or how long an idle keep-alive connection may stay open: slow clients could hold connections for ever. | Security review (medium) | **Fixed.** One connection loop for plain HTTP and TLS, with a 30-second header timeout that also closes idle connections. Long polls are unaffected. |
| 5 | Recovering an account (an administrator's password reset, or `admin bootstrap` on an existing user) left the API tokens made with the old password working. A token could also make tokens that survived its revocation. | Security review (low) | **Fixed.** Recovery revokes the user's API tokens. Tokens record the token that made them, and revoking a token revokes everything it made. Tests: `a_password_reset_ends_everything_the_old_password_opened`, `a_token_cannot_create_a_longer_lived_token`. Changing your own password keeps your tokens, as before (automation keeps working); revoke them in Tokens after a suspected compromise. |
| 6 | Diffs found secret fields only through `properties` and `items`. A secret field marked inside `$ref`, `allOf` or `additionalProperties` showed its reference in version diffs and promotion previews. | Security review (low) | **Fixed.** Diffs also hide any `secret://` string wherever it sits. Unit test in `diff.rs`. |
| 7 | Text from instances (reasons, labels, application versions) and environment and application names could carry terminal escape sequences to an operator's CLI. | Security review (low) | **Fixed.** Control characters refused in labels, versions and names, removed from reasons (keeping line breaks and tabs), and never printed by the CLI. Same test as #3. |
| 8 | Approval by someone else constrains rollouts, but an approver can publish to a protected environment directly. | Security review (low) | **Accepted and documented** (security model, "Not covered"). The approver role is the trust boundary. |
| 9 | Maintainers could mint and revoke consumer tokens for protected environments, where they cannot publish. | Security review (low) | **Fixed.** Approver role needed for both. Asserted in `access_control_across_projects_and_roles`. |
| 10 | Restore checked a backup's integrity and schema version but not its triggers: a backup with them dropped would restore history that is no longer append-only. | Security review (low) | **Fixed.** Every history trigger must be present exactly as the migrations created it. Test: `a_backup_without_its_history_triggers_is_refused`. |
| 11 | Backups were created with the default file mode, often readable by every user on Unix; they hold password and token hashes. | Security review (low) | **Fixed.** Mode 0600. |
| 12 | Informational: the Dockerfile's bootstrap example kept the password in a stopped container's environment; no HSTS when serving TLS directly; owners can tell which usernames exist when adding members; the rate limiter scans its map past 100,000 keys. | Security review | **Fixed** the first two (`--rm -i` with the password on standard input; `Strict-Transport-Security` when Tallyset terminates TLS). **Accepted** the last two: adding members is an owner action, and the scan needs 100,000 live source addresses. |
| 13 | Every dashboard page was checked against WCAG 2.1 AA in the light scheme only. | Mandate audit | **Fixed.** `yz-accessibility.spec.ts` checks every page in both schemes with the data in place. No violations found. |
| 14 | There was no proof that data written by an earlier release still opens. | Mandate audit | **Fixed.** `scripts/upgrade-test.sh` in CI: 1.0.0, 2.0.0 and 3.0.0 binaries write data, the new one opens it and uses it. |

## v3.0.0: Progressive delivery (2026-12-27)

**How it was reviewed**
- An independent code review of everything new in v3 (the rollout model, clock, health,
  authorization, the distribution change, CLI and dashboard), asked for wrong transitions, races
  between the clock and operators, authorization holes, instances ending on the wrong version,
  wake-ups, and leaks of values.
- The benchmark, with a new measure: polls while a rollout is open.
- Real SDK watchers through a rollout that rolls back, and the dashboard end to end with axe.

| # | Finding | Source | Outcome |
|---|---|---|---|
| 1 | The rollout clock woke every long poll of an environment on every tick while a step was held, even when nothing changed. A held step would turn long polling into one-second polling. | Review | **Fixed.** Only starting, advancing, completing and ending wake instances; waiting and pausing do not. |
| 2 | An instance that took the new version and then went silent dropped out of the health count after it went stale. A version that crashes the application on load would then advance on time alone, step after step. | Review | **Fixed.** Stale instances that reported on the new version stay counted, as failed unless they confirmed it. Test: `an_instance_that_goes_silent_after_taking_the_version_counts_as_failed`. ADR-008 amended. |
| 3 | The dashboard hid the Publish tab from maintainers in protected environments, so they could not start a rollout there, though the server allows it (it waits for an approver). | Review | **Fixed.** Maintainers see the form with "Roll out gradually" fixed on. End-to-end test: a maintainer starts one, cannot approve it, an approver does. |
| 4 | All due rollouts moved in one transaction, so one that could not move (an error ending it) stopped every rollout on the server, every second. | Review | **Fixed.** Each rollout moves in its own savepoint; a failure is logged and the others go on. Not covered by a test: no rollout can be made to fail this way through the API. |
| 5 | Confirmations count across the rollout, so `min_confirmed` gates the first step and later steps are gated by their hold. | Review | **Accepted and documented** (ADR-008, `docs/cli.md`). With #2, instances added by a step that fail or go silent during its hold stop the rollout. |
| 6 | `advance` on a paused rollout also resumes it. | Review | **Accepted and documented.** The operator chose to go on; the next tick applies the policy again. |
| 7 | Finished rollouts showed today's fleet as their health, and listing 50 of them scanned the fleet 50 times every three seconds while the dashboard was open. | Review | **Fixed.** A finished rollout shows the health recorded when it ended; only open rollouts are counted. Same test as #2. |
| 8 | A rollback during a rollout answered `unchanged` (the content matched) instead of `rollout_active`. | Integration test | **Fixed.** Publish, rollback and promote check for an open rollout first. |
| 9 | The OpenAPI contract test did not scan the new rollout handlers. | Contract test | **Fixed**, and the three rollout operations are documented. |
| 10 | Should delivery move to server-sent events for rollouts? | Benchmark | **No.** Polls with a rollout open: 4,704/s, against 4,697/s without (p50 3.3 ms both); fan-out unchanged. Long polling stays (ADR-003). |
| 11 | No Prometheus metrics for rollouts. | Mandate audit | **Fixed.** `tallyset_rollouts{state=…}`; alert on `paused` or on `rolled_back` rising. Asserted in `an_instance_that_goes_silent_after_taking_the_version_counts_as_failed`. |

## v2.0.0: Reliability (2026-12-27)

**How it was reviewed**
- Dogfooding: the TypeScript SDK integrated into an internal NestJS service and tested there
  against a real server ([examples/nestjs.md](../examples/nestjs.md)).
- An independent code review of everything new in v2 (compatibility, promotion, consumer checks,
  restore, doctor, dashboard), asked specifically for leaks of environment-scoped values,
  authorization gaps, races and data loss.
- The benchmark, with a new measure for the consumer checks.

| # | Finding | Source | Outcome |
|---|---|---|---|
| 1 | The SDK was ESM-only. Jest could not resolve it, and neither could `require` in a CommonJS application (NestJS). | Dogfooding | **Fixed.** A CommonJS build ships beside the ESM one. Test: `test/package.test.ts`, both entry points. |
| 2 | A refused publish said how many instances would reject the document, not which. | Dogfooding | **Fixed.** Consumer checks name the instances (sorted, up to 20), in the API, CLI and dashboard. |
| 3 | The SDK was not on npm and had no release artifact. | Dogfooding | **Fixed.** Releases attach it as an npm tarball. |
| 4 | Promotion removed environment-scoped array elements in text order (`/hosts/10` before `/hosts/2`). With 11 or more elements, one of staging's values reached production unreported. | Review | **Fixed** at the root: array positions are not identities across environments, so an array containing a scoped field is scoped as a whole. Test: `promotion_treats_arrays_with_scoped_fields_as_scoped`. |
| 5 | Promotion could replace production's scoped array elements with an empty array while reporting them kept. | Review | **Fixed** by #4. `kept` lists only what was actually set. Same test. |
| 6 | An invalid promotion returned the full plan in the error, including before and after values. | Review | **Fixed.** The error carries the report, `kept` and `left_out`, no values. Test asserts no value appears. |
| 7 | A promotion was not pinned to the source version that was reviewed. A publish to staging between preview and promote would ship an unreviewed version. | Review | **Fixed.** `expected_source_seq` returns 409 `source_moved`. The dashboard sends the previewed version; the CLI has `--from-seq`. Tests in the API and CLI suites. |
| 8 | If moving the database aside failed half way (Windows sharing violation), restore left the directory without `tallyset.db`. The next start would create an empty database. | Review | **Fixed.** Partial moves are undone, and a failed attempt's `-wal` and `-shm` are removed. Test: `a_restore_that_cannot_move_the_database_aside_changes_nothing` (Windows). |
| 9 | The pre-migration backup had a fixed name, so retrying a failed migration could not start. Restore's aside copy had a per-second name, which a second restore in the same second would overwrite. | Review | **Fixed.** Both names carry microseconds. Test: `a_failed_migration_changes_nothing` now retries. |
| 10 | Switching the promotion source left the previous source's preview on screen, and the button sent the new one. | Review | **Fixed.** Only a preview of the selected source is shown and sent. |
| 11 | `doctor` reported any lock error as "a server is using this directory". | Review | **Fixed.** Only "in use" means that; anything else is a warning with the error. |
| 12 | The publish benchmark ran before any consumer had registered, so it would not have measured the new consumer check. | Self-review | **Fixed.** New measure: about 0.9 ms per publish for 501 instances. |
| 13 | The roadmap promised "finer RBAC" in v2, but nothing in v2 needs it. | Mandate audit | **Deferred to v3.0.0**, where approvals and rollouts need per-environment permissions. Recorded in the roadmap. |
| 14 | MSRV was declared but never checked. | Self-review | **Fixed.** A CI job builds on exactly 1.89. |
| 15 | Two release candidates failed in CI. The SDK's entry-point test needed `dist/` at typecheck time. The dashboard tests expected the text from before instances were named; locally they had run against a stale `web/dist`. | Release candidate | **Fixed.** The test imports the package by name at run time, and the assertions are updated. Local end-to-end runs now always rebuild first, as `docs/testing.md` says. Nothing was tagged until a candidate passed. |

## v1.0.0: Core MVP (2026-12-27)

**How it was reviewed**
- An independent code review of the server's security-critical code (authentication,
  authorization, distribution, storage, rate limiting).
- The first benchmark run.
- An audit of the documentation's claims against the code and the CLI's `--help`.
- The accessibility (axe) and end-to-end suites.

| # | Finding | Source | Outcome |
|---|---|---|---|
| 1 | Login accepted usernames of any length. A flood of 2 MB names would grow the rate limiter's memory and fill the append-only audit log. A password typed into the username field was stored in the audit log. | Review | **Fixed.** Names that are not valid slugs are refused before any lookup or storage. Unknown names are audited as `unknown-user`. A per-address limit of 100 login attempts per 5 minutes is added. Test: `login_is_rate_limited_per_user_and_address`. |
| 2 | Failed logins were never audited. The audit row was written inside a transaction that the error then rolled back. | Found while fixing #1 | **Fixed.** The failure is committed before the error is returned. Same test. |
| 3 | Rate-limiter cleanup expired every entry by the window of the current request (60 s). A flood of keys could cut a 5-minute login lockout short. | Review | **Fixed.** Each entry expires by its own window. |
| 4 | Argon2 ran while holding the single database lock, so unauthenticated logins could stall distribution. | Review | **Fixed.** Password hashing and verification run on the blocking pool, outside the lock. Password changes are compare-and-swap on the old hash. |
| 5 | TOML syntax errors included the offending source line, so a value could be echoed. | Review | **Fixed.** The message and a position are kept; the excerpt is dropped. Test: `syntax_errors_do_not_echo_the_document`, for all three formats. |
| 6 | An expiring API token could create a token that never expires. | Review | **Fixed.** A new token never outlives the API token that creates it. Test: `a_token_cannot_create_a_longer_lived_token`. |
| 7 | Every poll made two synced writes (token last-used, consumer last-seen). Fan-out to 500 instances took 519 ms; polls topped out at 463/s. | Benchmark | **Fixed.** Writes happen only when the stored time is old enough. Now 69 ms and 5,246/s. See [benchmarks.md](../benchmarks.md). |
| 8 | Timestamps had a variable number of fractional digits, so string comparison was wrong within a second. This affected session and token expiry, staleness, and #7. | Found while fixing #7 | **Fixed.** Timestamps are fixed width (microseconds). Test: `timestamps_are_fixed_width_and_sort_as_strings`. |
| 9 | Append-only history was protected only by a source-code scan. | Self-review | **Fixed.** Database triggers abort `UPDATE` and `DELETE`. Test: `the_database_refuses_to_rewrite_history`. |
| 10 | No test showed that the server log is free of secrets. | Mandate audit | **Fixed.** The CLI end-to-end test scans the server log for the password, both tokens and document values. |
| 11 | The dashboard's project links failed WCAG 2.5.3: the visible label was not part of the accessible name. | axe | **Fixed** before the dashboard commit. |
| 12 | The OpenAPI document had a YAML syntax error. | Contract test | **Fixed.** The contract test parses it strictly. |
| 13 | Documentation claimed a non-existent `x-tallyset-deprecated` keyword, slug unit tests, and a wrong polling interval. | Doc audit | **Fixed.** |
| 14 | A version that was `confirmed` and later crashes cannot be reported `failed`, because `confirmed` is terminal. | Review | **Deferred to v2.0.0.** Health after confirmation belongs with adoption health and diagnostics. |
| 15 | The SQLite connection is shared behind one mutex, so reports are serialized at about 840/s. | Benchmark | **Accepted for v1.** Enough for fleets in the tens of thousands at normal rollout rates. Revisit with a read connection pool if a measurement demands it. |
