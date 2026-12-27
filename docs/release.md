# Releasing

Versions follow [Semantic Versioning](https://semver.org). The HTTP API (`/api/v1`, `/dist/v1`),
the CLI's commands and exit codes, and the database format are the public interface.

1. Make sure `main` is green.
2. Set the same version in `Cargo.toml` (workspace), `web/package.json` and
   `sdk/typescript/package.json`; run `cargo build` and `npm install` in both folders to update the
   lock files.
3. Move the `Unreleased` entries in `CHANGELOG.md` under `## [X.Y.Z] - YYYY-MM-DD`; add upgrade
   notes and known limitations.
4. Commit, tag `vX.Y.Z`, push the tag.

The release workflow (`.github/workflows/release.yml`) then:

- checks that the tag, the three versions and the changelog agree;
- runs the full CI;
- builds the dashboard once and the binary for Linux x86-64, Windows x86-64 and macOS arm64, and
  checks that each binary reports the release version;
- packages each with the dashboard, license, readme and changelog, and writes `SHA256SUMS`;
- records signed build provenance for every file it publishes, and creates the GitHub release with
  the changelog section as notes;
- builds, tests and pushes the container image, with its own provenance.

After it finishes, run **Actions → verify-release → Run workflow** with the version: on Linux,
macOS and Windows it downloads the published archive, checks its checksum, contents, permissions
and version, and starts, uses, stops and restarts it (`scripts/release-smoke.sh`, which also runs
locally). Then check provenance: `gh attestation verify <archive> -R bloopdex/tallyset`, and
`gh attestation verify oci://ghcr.io/bloopdex/tallyset:X.Y.Z -R bloopdex/tallyset`. The
[maintenance policy](maintenance.md) says when a patch release is due.

A release can be rehearsed with **Actions → Release → Run workflow**: everything except creating
the release runs, and the archives are kept as workflow artifacts.
