# Security model

How to report a vulnerability: [SECURITY.md](../SECURITY.md).

## Assets and trust boundaries

| Asset | Where | Protection |
|---|---|---|
| Configuration documents | Server database, consumer caches | Authorization per project and environment; consumer tokens scoped to one application and environment. |
| Secret values | **Never** on the server | Documents carry `secret://provider/path` references; the SDK resolves them inside the application. The SDK cache holds references only. |
| Passwords | Server database | Argon2id hashes; constant work for unknown users. |
| API and consumer tokens | Shown once, then SHA-256 hashes | Revocable, can expire, prefix shown for identification. |
| History and audit | Server database | Append-only: code test plus database triggers. |

Boundaries: browser ↔ server (session cookie and CSRF), CLI or automation ↔ server (API token),
application instance ↔ server (consumer token), server ↔ disk (file permissions; the data
directory is created 0700 on Unix).

## Threats and controls

| Threat | Control | Evidence |
|---|---|---|
| A secret is published in clear | Schema fields marked `x-tallyset-secret` accept only `secret://` references; validation fails otherwise. | `core::schema` tests, CLI test with `plain-text-key` |
| Values leak through errors, logs, audit or diffs | Validation reports carry pointers and rules, never values; syntax errors carry a position, never the source line; request logs carry method, path, status and timing only; audit details carry identifiers and messages; diffs mask secret fields and any `secret://` string, wherever the schema marks it. | `invalid_documents_are_refused_without_echoing_values`, `diffs_mask_secret_references`, CLI test scanning the server log for password, tokens and values |
| A leaked short-lived token minting a permanent one | An API token created with an API token never outlives it, and revoking a token revokes every API token made with it. Consumer tokens are an environment's credentials, so they are not part of that cascade (see "Not covered"). | `a_token_cannot_create_a_longer_lived_token` |
| An account taken over, then recovered | An administrator's password reset, and `admin bootstrap` on an existing user, end the user's sessions and revoke their API tokens. | `a_password_reset_ends_everything_the_old_password_opened` |
| Stolen consumer token | Reads one application's configuration in one environment and reports adoption; nothing else. Revocable. At most `--max-instances` (10,000) live instances per environment. Instances that went stale stop counting, so a holder who keeps inventing instances still adds rows, at the request-rate limit and visible as `consumer.registered` audit events: revoke the token. Reports through it are believed: its holder can skew the health of a rollout in that environment, which is why tokens for a protected environment are minted and revoked by approvers only. | `consumer_tokens_are_scoped_and_revocable`, `a_consumer_token_cannot_flood_an_environment_with_instances`, `access_control_across_projects_and_roles` |
| Cross-project discovery | No access answers 404, like a project that does not exist. | `access_control_across_projects_and_roles` |
| Privilege escalation | Roles viewer < maintainer < approver < owner per project; protected environments need approver; administration needs the admin flag. | same |
| CSRF from another site | `SameSite=Strict` cookie and a CSRF token header on every state-changing request with a session. | `sessions_need_csrf_for_writes_and_end_on_logout` |
| Password guessing and spraying | 10 attempts per 5 minutes per user and address, 100 per address; Argon2id, computed outside the database lock, at most two at a time per CPU (a burst waits, then gets 429, instead of exhausting memory); an IPv6 client counts as its /64, since one host usually holds a whole /64; behind a proxy, `--trusted-proxy` makes the limits see each client rather than the proxy (also when a dual-stack listener sees the proxy as an IPv4-mapped address); failed attempts are audited (names that are no user are recorded as `unknown-user`, since people type passwords into the username field). | `login_is_rate_limited_per_user_and_address`, `an_ipv6_client_is_its_64`, `only_a_trusted_proxy_names_the_client`, `behind_a_trusted_proxy_each_client_has_its_own_rate_limit` |
| Request flooding | Per-address request limit (default 6000/min; an IPv6 /64 counts as one address). | `behind_a_trusted_proxy_each_client_has_its_own_rate_limit` |
| Slow or idle connections holding the server | Each request's headers must arrive within 30 s, and keep-alive connections idle that long are closed, with or without TLS; a TLS handshake has 10 s; a request, its body included, must be answered within 90 s (`408` otherwise), so a client that drips its body is cut off. Long polls (at most 60 s) are unaffected. The number of connections is not limited (see "Not covered"). | `tests/connections.rs`: idle, dripped headers, idle keep-alive, dripped body, stalled TLS handshake, 200 idle connections, long poll |
| Terminal escape sequences in text from instances | Labels and application versions with control characters are refused; control characters are removed from reasons; names are checked as text; the CLI prints no control characters. | `a_consumer_token_cannot_flood_an_environment_with_instances` |
| Interception | Plain HTTP refused off loopback unless explicitly behind a TLS proxy; TLS via rustls. | `serve_refuses_plain_http_off_loopback` |
| Clickjacking, script injection in the dashboard | CSP `default-src 'self'` without inline scripts, `X-Frame-Options: DENY`, `nosniff`, React escaping. | `security_headers_are_set` |
| Lost update between two operators | Compare-and-swap publishing (`expected_seq`). | `two_operators_racing_one_wins_one_gets_a_conflict` |
| Forged or misdirected adoption report | Report must carry the version's content hash; consumer token scopes it to its application and environment. | `reports_are_idempotent_monotonic_and_hash_checked` |
| Tampered SDK cache | The cache is ignored if its content no longer matches its hash. | SDK tests |
| Rewriting history | Triggers abort `UPDATE`/`DELETE` on append-only tables. | `the_database_refuses_to_rewrite_history` |
| Publishing what running instances would reject | Documents are validated against every schema version active instances declared; refused (`409`) unless forced, and a forced publish is audited with the schema versions concerned. | `publishing_is_checked_against_the_schemas_running_consumers_declared` |
| Promotion overwriting environment-specific values (endpoints, credentials references) | Fields marked `x-tallyset-scope: environment` keep the target's values. | `promotion_carries_shared_fields_and_keeps_environment_ones`, `promotion_keeps_the_target_environment_values` |
| Restoring a corrupt or tampered backup, or two processes writing one database | Backups are created readable by the owner only (on Unix, before any byte is written), verified after writing and before restoring (integrity, schema version, and every history trigger present exactly as the migrations wrote it); the current database is kept aside and put back on failure; a lock file allows one process per data directory. | `restore_replaces_the_database_after_verifying_the_backup`, `a_backup_without_its_history_triggers_is_refused`, CLI test (second server refused) |
| Diagnostics leaking secrets | `tallyset doctor` prints statuses, counts and identifiers, never tokens or document values. | `schema_checks_compatibility_and_promotion_through_the_binary` |
| A bad version reaching every instance at once | Rollouts give it to a share of instances first and roll back or pause on their rejections and failed health checks; the clock acts without anyone watching. | `failures_roll_back_and_everyone_returns_to_the_baseline_content`, SDK `a_canary_rollout_that_is_rejected_rolls_everyone_back` |
| A rollout bypassing protected-environment review | In a protected environment a rollout waits for approval by someone other than its creator; resume and advance need an approver; a rollout cannot change the head while publishing is blocked. | `protected_environments_need_someone_else_to_approve` |
| Parser bombs: deep nesting, YAML alias expansion, huge inputs, invalid encodings | Size limit (1 MiB) before parsing; the parsers' own recursion limits and a depth limit (64); YAML aliases cannot expand without bound; every input refused in well under a second. | `robustness.rs` (`deep_nesting_in_every_format`, `yaml_aliases_cannot_expand_without_bound`, `duplicate_keys_size_and_encoding`); fuzzing (`fuzz/`, in CI) |
| Regular-expression denial of service through a schema `pattern` | Patterns run on a linear-time engine, with a backtracking limit for features that need one (lookaround, backreferences). | `patterns_cannot_backtrack_for_ever` |
| A schema making the server fetch URLs or read files (`$ref`) | The schema library is built without HTTP or file resolvers; remote and file references are refused. | `schemas_never_fetch_remote_or_local_references` |
| Crashes on unexpected input | Random bytes and near-valid text in every format, random schemas and documents: property tests on every CI run, and coverage-guided fuzzing (libFuzzer) of the same code. | `robustness.rs`, `fuzz/fuzz_targets` |
| Removing recent history (a bug, a mistaken statement, misuse of retention) | Adoption history can be deleted only before the cutoff of a recorded retention run, enforced by a database trigger; runs are append-only and audited; versions, schemas, rollouts and audit are never pruned. | `adoption_history_can_only_be_pruned_before_a_recorded_cutoff`, `pruning_removes_old_adoption_history_and_long_gone_instances_only` |
| Audit trail lost with the server | Incremental export as JSON Lines (`audit --export --after`), values never included. | CLI test (export scanned for values) |
| Container running as root or serving plain HTTP by accident | The image runs as uid 65532 on a distroless base and keeps the plain-HTTP refusal. | `scripts/image-test.sh` (CI) |
| A substituted release artifact | `SHA256SUMS` detects a corrupted download. From 4.0.1, archives, the SDK tarball and the container image carry signed build provenance: `gh attestation verify <file> -R bloopdex/tallyset`. Each release is checked on every platform from its public downloads. | `release.yml`, `verify-release.yml`, `scripts/release-smoke.sh` |
| Vulnerable dependency | `cargo deny` (advisories, licenses, sources) and `npm audit` in CI; Dependabot. | CI |

## STRIDE by boundary

| Boundary | Spoofing | Tampering | Repudiation | Information disclosure | Denial of service | Elevation of privilege |
|---|---|---|---|---|---|---|
| Browser ↔ server | Argon2id passwords, rate-limited login; session cookie `HttpOnly`, `Secure`, `SameSite=Strict` | CSRF token on every write; TLS | Audit log with actor for every change | Values never in errors, logs or audit; CSP | Request and login rate limits; body size limit | Roles checked per project and environment on every request |
| CLI, automation ↔ server | API tokens, hashed at rest, expiring, revocable | TLS; compare-and-swap on publish | Audit log (token's user) | As above | As above | A token never outlives the token that created it |
| Application instance ↔ server | Consumer token scoped to one application and environment | Reports must carry the version's content hash | Adoption events per report | A consumer token reads only its configuration; secrets are references | Long polls cost nothing while waiting; rate limit | Consumer tokens cannot reach the management API |
| Server ↔ disk | Lock file: one process per data directory | Append-only tables enforced by triggers; retention bounded by recorded cutoffs | Retention runs recorded | Data directory 0700; no secret values stored | Size and depth limits before storing | Host access is out of scope (see below) |
| Schema and document input | — | Canonical form and hash | — | Diagnostics name fields, never values | Parser, depth and regular-expression limits; no remote references | — |

## Security checklist (v4.0.0)

Each item is checked against the code and a test or CI job, not only this document.

| Item | Status | Evidence |
|---|---|---|
| Every endpoint authenticates, except health, login and the dashboard's static files | Done | `access_control_across_projects_and_roles`, OpenAPI contract test |
| Authorization per project and environment role, protected environments, approvals by someone else | Done | `access_control_across_projects_and_roles`, `protected_environments_need_someone_else_to_approve` |
| Passwords: Argon2id, constant work for unknown users, rate-limited, failures audited | Done | `login_is_rate_limited_per_user_and_address` |
| Tokens: random, shown once, stored hashed, expiring, revocable | Done | `consumer_tokens_are_scoped_and_revocable`, `a_token_cannot_create_a_longer_lived_token` |
| Sessions: `HttpOnly`, `Secure`, `SameSite=Strict`, CSRF on writes, end on logout and password reset | Done | `sessions_need_csrf_for_writes_and_end_on_logout` |
| Transport: TLS or an explicit proxy flag; plain HTTP off loopback refused | Done | `serve_refuses_plain_http_off_loopback`, `scripts/image-test.sh` |
| Security headers: CSP without inline code, frame denial, `nosniff` | Done | `security_headers_are_set` |
| Input limits: body, document size and depth, labels, messages | Done | `robustness.rs`, API validation tests |
| No values in errors, logs, audit, diffs, doctor output, exports | Done | `invalid_documents_are_refused_without_echoing_values`, `diffs_mask_secret_references`, CLI log and export scans, corpus test |
| Secrets only as references; literal secrets refused | Done | `core::schema` tests, corpus `plain-secret` |
| Append-only history enforced by the database | Done | `the_database_refuses_to_rewrite_history`, retention cutoff test |
| SQL built only from fixed fragments; parameters for every value | Done | Review of `format!` in SQL (rollout, audit, retention, distribution) |
| Dependencies: advisories, licenses, sources | Done | `cargo deny` and `npm audit` in CI, Dependabot (Cargo, npm, Actions, Docker) |
| Fuzzing and property tests of every parser and the schema code | Done | `fuzz/` (CI job), `robustness.rs` |
| Upgrades keep data; backups before migrations; verified restore | Done | `scripts/upgrade-test.sh` (CI, from every earlier release), `restore_replaces_the_database_after_verifying_the_backup` |
| Independent security review of the whole server | Done for 4.0.0 (12 findings, none critical or high; fixed or accepted below) | [improvement log](project/improvement-log.md), v4.0.0 |
| Post-release review of the released code | Done after 4.0.0 (2 medium, 5 low, 2 informational; none critical or high); fixed in 4.0.1 or documented below | [improvement log](project/improvement-log.md), v4.0.1 |

## Not covered

- Someone with write access to the data directory or the host can read or change everything.
  Encrypt the disk and restrict the host.
- Documents are stored unencrypted. Keep secrets out of them; that is what references are for.
- Single sign-on (OIDC) and multi-factor authentication are not implemented.
- Tokens are bearer tokens: anyone holding one can use it until it expires or is revoked.
- Approval by someone else applies to rollouts. An approver can still publish, promote or roll back
  a protected environment directly; give the approver role only to people trusted with that.
- Any project viewer can read documents, `secret://` references included: references are pointers,
  not secrets (ADR-005). Diffs hide them anyway, wherever they sit.
- Base images are pinned by tag, not digest; Dependabot proposes updates.
- The number of open connections is not limited. Each one is limited in time (above), but a client
  within the request-rate limit can keep thousands open, and a client that stops reading a large
  response keeps its connection. Exposed to the internet, run Tallyset behind a reverse proxy with
  connection limits, and give the process enough file descriptors for the fleet (each waiting
  instance holds one connection for up to 60 s).
- Consumer tokens outlive the API token or the person that created them: revoking that token, a
  password reset or removing the user leaves them working, on purpose, since revoking them would cut
  off running instances. After a compromise, find the consumer tokens it created in the audit log
  (`consumer_token.created`, with the actor) and revoke them (`tallyset token revoke-consumer`).
- A restore checks a backup's integrity, not who wrote it: an altered backup can hold any data, an
  extra administrator for example. Keep backups where only operators can write.
- On Windows, the data directory and backups get the permissions of the folder they are in.
