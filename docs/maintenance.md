# Maintenance policy

Tallyset is in maintenance from 4.0.0: it receives fixes, security updates and dependency updates,
not new features. This page says what users can rely on and what the maintainer does, and when.

## Supported releases

| Line | Status | Gets |
|---|---|---|
| 4.x (latest 4.0.x) | **Supported** | Security fixes, defect fixes, dependency updates |
| 3.x and earlier | Not supported | Nothing. Upgrade: every earlier data directory opens in 4.x (tested) |

Only the latest release of the current major line is supported ([SECURITY.md](../SECURITY.md)).
A fix is never backported to an older line; upgrading within a major version is always safe.

**End of life.** A major line stops receiving fixes when the next major version is released, after
an overlap of at least six months for security fixes. If maintenance itself ends, the README and the
repository description will say so, and the repository will be archived, not deleted; the last
release stays downloadable.

## Compatibility promises

- **API, protocol, CLI, schema annotations, metrics, SDKs:** [API stability and deprecation policy](api/stability.md).
  Nothing listed there changes incompatibly within 4.x.
- **SDKs:** an SDK from any 2.x or later release works with any later server of the same protocol
  version (`/dist/v1`). The TypeScript SDK declares Node.js 20 or later (`engines`) and is tested
  on Node.js 24 in CI; the Rust SDK supports the workspace MSRV (Rust 1.89).
- **Database and migrations:** a release opens and migrates a data directory written by any earlier
  release, checked on every CI run from every published release (`scripts/upgrade-test.sh`). A
  migration only adds: tables, columns, indexes, triggers. Released migrations are never edited.
  Before migrating, the server writes a backup beside the database. Downgrades are refused: restore
  that backup instead.
- **Backups:** `tallyset admin backup` writes a standalone SQLite file; any release of the same or a
  later version restores it, and migrates it when the server next opens the data directory, as
  with any older database. The restore refuses a backup whose integrity or history triggers do not check out.

## Supported platforms

Release archives: Linux x86-64 (glibc), Windows x86-64, macOS arm64, and the container image
`ghcr.io/bloopdex/tallyset` (Linux x86-64). Other platforms may build from source (`cargo build
--release`) but are not tested. Every release is checked on each archive platform from its public
downloads (`verify-release` workflow). The macOS binary is not notarized: a copy downloaded through
a browser must be cleared with `xattr -d com.apple.quarantine tallyset`.

## Patch releases

A patch release (4.0.x) is made when there is at least one of:

- a security fix of any severity;
- a defect that loses or corrupts data, breaks an upgrade, or breaks a documented interface;
- a dependency update that fixes a published vulnerability in code Tallyset uses.

Documentation, test and CI changes alone do not make a release. Each patch release has a changelog
section, a regression test for each fix, a green release-candidate run, published checksums and
provenance, and a passing `verify-release` run after publishing. Published tags and releases are
never moved or rewritten; a broken release is followed by a new one.

## Security reports

Privately through GitHub security advisories ([SECURITY.md](../SECURITY.md)); an answer within 7
days. A confirmed vulnerability is fixed with a regression test and released as a patch, with an
advisory once the release is out.

## Dependency updates

Dependabot proposes Cargo, npm, GitHub Actions and Docker base image updates weekly. A pull
request is merged when CI is green; a major version is merged only when the project's other
dependencies support it. Currently held back (`.github/dependabot.yml`):

| Held back | Why | Revisit when |
|---|---|---|
| TypeScript 7 (dashboard, SDK) | The SDK's CommonJS build uses node10 module resolution, which TypeScript 7 removes; typescript-eslint and eslint-plugin-jsx-a11y do not support it yet | typescript-eslint declares support for TypeScript 7, and the SDK's CommonJS build is moved to `node16` resolution and its package test passes |
| ESLint 10, `@eslint/js` 10 (dashboard) | eslint-plugin-jsx-a11y and typescript-eslint peer ranges stop at ESLint 9 | both plugins' peer ranges include ESLint 10 |

`cargo deny` (advisories, licenses, sources) and `npm audit` run in CI on every push.

## Maintenance checklist

Weekly:

- [ ] Merge or close Dependabot pull requests (green CI; majors per the table above).
- [ ] Look at failing CI runs on `main`.

Monthly:

- [ ] Run `cargo deny check` and `npm audit --omit=dev` (web, sdk/typescript) locally if CI has
      not run in that time; a new advisory against a used crate means a patch release.
- [ ] Check whether the held-back majors above can be taken (their "revisit when" condition).
- [ ] Answer open issues and security advisories.

For each release:

- [ ] Follow [release.md](release.md): version bump, changelog with upgrade notes, release
      candidate run, tag.
- [ ] After publishing: run the `verify-release` workflow for the version; check
      `gh attestation verify` on one archive and the image; pull the image anonymously.
- [ ] Update the README's "Current release" line and `docs/sdk.md`'s tag.

Each year, or before a new major version:

- [ ] An independent security review of the server; record findings and outcomes in the
      [improvement log](project/improvement-log.md).
- [ ] Re-run the [benchmarks](benchmarks.md) and compare with the targets.
- [ ] Review the "Not covered" list in [security.md](security.md).
