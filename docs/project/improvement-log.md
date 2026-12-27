# Improvement log

After each milestone the work is reviewed: by a fresh reviewer who did not write the code, against
the measurements, and against the mandate. Each finding is fixed before the release or deferred
with a reason. Newest first.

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
