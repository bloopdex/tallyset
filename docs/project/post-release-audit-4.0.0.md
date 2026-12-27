# Post-release audit of 4.0.0

Date: 2026-12-27. Scope: the released 4.0.0 and the repository after it, before any change.
Outcome: a patch release, 4.0.1, and the maintenance baseline ([maintenance.md](../maintenance.md)).

## Starting state (verified, not taken from the 4.0.0 report)

| Item | State found |
|---|---|
| `main` | `50eccda`, equal to `origin/main`, working tree clean; CI green on it |
| Tag `v4.0.0` | On `b157ade` ("docs, release: 4.0.0"); release run green |
| GitHub release 4.0.0 | Published 2026-12-27T14:29:12Z, not draft or prerelease, Latest; assets: Linux x86-64, Windows x86-64 and macOS arm64 archives, `tallyset-sdk-4.0.0.tgz`, `SHA256SUMS` |
| Checksums | All four assets match `SHA256SUMS` (downloaded again for this audit) |
| Repository | Public, 0 forks, 0 stars; description and topics set |

## Outstanding items from the 4.0.0 report, and what happened

| Item | Result |
|---|---|
| Public documents named private projects | Removed from the current documents (below); still in history |
| Linux and macOS archives only checksum-verified | Each archive was run on its own platform from the public download: checksum, exact contents, executable bit, version, start, dashboard, sign-in, a write, orderly stop on SIGTERM (Unix), database check, restart with data intact. `verify-release` run 52145640565: Linux x86-64, macOS arm64 and Windows x86-64 pass |
| Idle-connection close inferred from hyper's source | Now tested against the real connection loop (`tests/connections.rs`). The 30 s header limit, the idle keep-alive close and the TLS handshake limit behave as documented. The tests found that a request **body** had no time limit at all: fixed in 4.0.1 |
| Second security review | 9 findings (2 medium, 5 low, 2 informational, none critical or high): 5 fixed, 4 documented ([improvement log](improvement-log.md), v4.0.1) |
| Dogfooding record | Matches the private branch: SDK 2.0.0 in a NestJS service, four integration tests. Re-run against the released 4.0.0 server with SDK 2.0.0 and 4.0.0: all pass. The branch was never pushed; no code from it is in this repository |
| Deferred TypeScript 7 and ESLint 10 | Still held back: the conditions are recorded in [maintenance.md](../maintenance.md#dependency-updates) |

## Privacy review

**Searched:** every tracked file, every commit on every branch and tag, the 4.0.0 release
assets (archives unpacked, binaries included), the SDK tarball, and the container image's
contents (the Dockerfile copies only the binary and the built dashboard into it).

**Found in the current files:** names of the owner's other, private projects in the Phase 0
research and product documents, in ADR-001, 002, 004, 005, 006 and 007, in the architecture
documents, the baseline, the roadmaps and the README (one mention), plus references to the owner's
internal records and notes, and one project name in a unit test's example string. Replaced by
descriptions ("an internal NestJS API", "a planned build-time configuration language", "the owner's
earlier Rust servers"); the reasoning and conclusions are unchanged. ADR-001's file name contained a
name and was renamed. No local paths, personal e-mail addresses, credentials, tokens or private keys
were found, in the files or in history. Commits carry the owner's name and a project e-mail address,
as intended.

**Still visible in history:**

| Where | Private names |
|---|---|
| Every commit before the 4.0.1 cleanup, from the first (`3772344`) | Yes, in the Phase 0 documents and ADRs |
| Tags `v1.0.0` … `v4.0.0`, and GitHub's automatic source archives on those four releases | Yes |
| GitHub pull request refs (`refs/pull/1` … `11`), kept by GitHub | Yes (they contain the same documents) |
| Release archives (all four releases) | One name, in the README; none in the binaries or the dashboard |
| TypeScript SDK tarballs | No |
| Container image | No |

**Would rewriting history remove it?** Not completely. Rewriting `main` and the tags would need a
force-push and moving all four release tags, which changes every commit hash. The four published
releases would point at commits that no longer exist in the branch, their source archives and
checksums would change, Cargo users pinned to `tag = "v4.0.0"` would get different commits, and
the upgrade test, which downloads the published releases, would test binaries built from commits
no longer in the history. GitHub would still serve the old commits through the pull request refs and
by hash until GitHub support purges them, and any clone or cache made since the repository became
public would keep them.

**Assessment.** The names are project names and short descriptions of the owner's own work, with
no credentials, personal data or customer information. The repository has been public for under a
day, with no forks or stars. Against that, a rewrite would invalidate four published releases and
still not guarantee removal. The cleanup in the current files is therefore the proportionate step.
A rewrite has not been done, and needs the owner's explicit decision. If the owner wants it, the
procedure would be a history rewrite, re-tagging, re-publishing the releases, and asking GitHub
support to purge cached views and pull request refs.

## Patch release decision

4.0.1 is warranted under the [patch-release criteria](../maintenance.md#patch-releases): it fixes
security defects in released code (slow-body connections, IPv6 rate-limit evasion, IPv4-mapped
proxy matching, backup permissions, the CLI loopback check), each with a regression test, and
adds signed provenance to the release pipeline. There is no migration and no interface change.
