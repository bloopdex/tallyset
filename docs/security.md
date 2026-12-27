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
| Values leak through errors, logs, audit or diffs | Validation reports carry pointers and rules, never values; syntax errors carry a position, never the source line; request logs carry method, path, status and timing only; audit details carry identifiers and messages; diffs mask secret fields. | `invalid_documents_are_refused_without_echoing_values`, `diffs_mask_secret_references`, CLI test scanning the server log for password, tokens and values |
| A leaked short-lived token minting a permanent one | A token created with an API token never outlives it. | `a_token_cannot_create_a_longer_lived_token` |
| Stolen consumer token | Reads one application's configuration in one environment and reports adoption; nothing else. Revocable. | `consumer_tokens_are_scoped_and_revocable` |
| Cross-project discovery | No access answers 404, like a project that does not exist. | `access_control_across_projects_and_roles` |
| Privilege escalation | Roles viewer < maintainer < approver < owner per project; protected environments need approver; administration needs the admin flag. | same |
| CSRF from another site | `SameSite=Strict` cookie and a CSRF token header on every state-changing request with a session. | `sessions_need_csrf_for_writes_and_end_on_logout` |
| Password guessing and spraying | 10 attempts per 5 minutes per user and address, 100 per address; Argon2id, computed outside the database lock; failed attempts are audited (names that are no user are recorded as `unknown-user`, since people type passwords into the username field). | `login_is_rate_limited_per_user_and_address` |
| Request flooding | Per-address request limit (default 6000/min). | access middleware |
| Interception | Plain HTTP refused off loopback unless explicitly behind a TLS proxy; TLS via rustls. | `serve_refuses_plain_http_off_loopback` |
| Clickjacking, script injection in the dashboard | CSP `default-src 'self'` without inline scripts, `X-Frame-Options: DENY`, `nosniff`, React escaping. | `security_headers_are_set` |
| Lost update between two operators | Compare-and-swap publishing (`expected_seq`). | `two_operators_racing_one_wins_one_gets_a_conflict` |
| Forged or misdirected adoption report | Report must carry the version's content hash; consumer token scopes it to its application and environment. | `reports_are_idempotent_monotonic_and_hash_checked` |
| Tampered SDK cache | The cache is ignored if its content no longer matches its hash. | SDK tests |
| Rewriting history | Triggers abort `UPDATE`/`DELETE` on append-only tables. | `the_database_refuses_to_rewrite_history` |
| Publishing what running instances would reject | Documents are validated against every schema version active instances declared; refused (`409`) unless forced, and a forced publish is audited with the schema versions concerned. | `publishing_is_checked_against_the_schemas_running_consumers_declared` |
| Promotion overwriting environment-specific values (endpoints, credentials references) | Fields marked `x-tallyset-scope: environment` keep the target's values. | `promotion_carries_shared_fields_and_keeps_environment_ones`, `promotion_keeps_the_target_environment_values` |
| Restoring a corrupt backup, or two processes writing one database | Backups are verified after writing and before restoring; the current database is kept aside and put back on failure; a lock file allows one process per data directory. | `restore_replaces_the_database_after_verifying_the_backup`, CLI test (second server refused) |
| Diagnostics leaking secrets | `tallyset doctor` prints statuses, counts and identifiers, never tokens or document values. | `schema_checks_compatibility_and_promotion_through_the_binary` |
| A bad version reaching every instance at once | Rollouts give it to a share of instances first and roll back or pause on their rejections and failed health checks; the clock acts without anyone watching. | `failures_roll_back_and_everyone_returns_to_the_baseline_content`, SDK `a_canary_rollout_that_is_rejected_rolls_everyone_back` |
| A rollout bypassing protected-environment review | In a protected environment a rollout waits for approval by someone other than its creator; resume and advance need an approver; a rollout cannot change the head while publishing is blocked. | `protected_environments_need_someone_else_to_approve` |
| Vulnerable dependency | `cargo deny` (advisories, licenses, sources) and `npm audit` in CI; Dependabot. | CI |

## Not covered

- Someone with write access to the data directory or the host can read or change everything.
  Encrypt the disk and restrict the host.
- Documents are stored unencrypted. Keep secrets out of them; that is what references are for.
- Single sign-on (OIDC) and multi-factor authentication are not implemented.
- Tokens are bearer tokens: anyone holding one can use it until it expires or is revoked.
