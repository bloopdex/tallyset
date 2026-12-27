# Operating Tallyset

## Install

Download the archive for your platform from the
[releases page](https://github.com/bloopdex/tallyset/releases) and check it:

```sh
sha256sum -c SHA256SUMS --ignore-missing      # Linux; on macOS: shasum -a 256 -c SHA256SUMS --ignore-missing
tar xzf tallyset-<version>-<target>.tar.gz    # Windows: unzip the .zip
```

From 4.0.1, check where an archive was built as well: `gh attestation verify <archive> -R bloopdex/tallyset`.
The macOS binary is not notarized; if it was downloaded with a browser, clear the quarantine flag
first: `xattr -d com.apple.quarantine tallyset`.

Each archive holds the `tallyset` binary and the dashboard (`web/`). To build from source:
`cargo build --release -p tallyset-cli` and `cd web && npm ci && npm run build`.

## Container

The image `ghcr.io/bloopdex/tallyset` (from 4.0.0) holds the binary and the dashboard on a
distroless base and runs as an unprivileged user (uid 65532). Data lives in the `/data` volume.

```sh
# Once: the first administrator (password from TALLYSET_PASSWORD).
docker run --rm -e TALLYSET_PASSWORD -v tallyset:/data ghcr.io/bloopdex/tallyset:4.0.0 admin bootstrap
# With TLS in the container:
docker run -d --name tallyset -v tallyset:/data -v /etc/tallyset/tls:/tls:ro -p 8470:8470 \
  -e TALLYSET_TLS_CERT=/tls/cert.pem -e TALLYSET_TLS_KEY=/tls/key.pem ghcr.io/bloopdex/tallyset:4.0.0
# Or behind a TLS-terminating proxy on the same host or network:
docker run -d --name tallyset -v tallyset:/data -p 127.0.0.1:8470:8470 \
  ghcr.io/bloopdex/tallyset:4.0.0 serve --allow-plaintext
```

Without TLS or `--allow-plaintext` the container exits with an explanation rather than serve plain
HTTP. Other commands run the same way (`docker exec tallyset tallyset admin backup --to
/data/backup.db`). Probe `/healthz` for liveness and `/readyz` for readiness.

## First start

```sh
TALLYSET_PASSWORD='a long password' tallyset admin bootstrap --data /var/lib/tallyset
tallyset serve --data /var/lib/tallyset --web /opt/tallyset/web \
  --listen 0.0.0.0:8470 --tls-cert /etc/tallyset/cert.pem --tls-key /etc/tallyset/key.pem
```

`bootstrap` creates the first administrator; run again, it resets that user's password and ends
their sessions (the recovery path if the password is lost). The password comes from
`TALLYSET_PASSWORD` or the first line of standard input, never from a command-line argument.

## Settings

| Flag | Environment | Default | Meaning |
|---|---|---|---|
| `--data` | `TALLYSET_DATA` | `tallyset-data` | Data directory (created with mode 0700 on Unix). |
| `--listen` | `TALLYSET_LISTEN` | `127.0.0.1:8470` | Address and port. |
| `--tls-cert`, `--tls-key` | `TALLYSET_TLS_CERT`, `TALLYSET_TLS_KEY` | — | PEM certificate chain and key; enables HTTPS. |
| `--web` | `TALLYSET_WEB` | — | Directory of the built dashboard. Without it, only the API is served. |
| `--allow-plaintext` | — | off | Serve plain HTTP on a non-loopback address. Use only behind a TLS-terminating proxy. |
| `--stale-after` | — | 150 | Seconds of silence after which a consumer counts as stale. |
| `--rate-limit` | — | 6000 | Requests per minute per client address (0 = off). |
| — | `TALLYSET_LOG` | `info` | Log filter (`warn`, `debug`, `tallyset_server=debug`…). |

Plain HTTP is refused on any non-loopback address unless `--allow-plaintext` is given. Session
cookies are `Secure`, so the dashboard needs HTTPS (or `localhost`) in a browser.

## Behind a reverse proxy

Terminate TLS at the proxy and pass `--allow-plaintext --listen 127.0.0.1:8470`. Long polls last
up to 60 seconds: set the proxy's read timeout to at least 90 seconds. nginx:

```nginx
location / {
    proxy_pass http://127.0.0.1:8470;
    proxy_read_timeout 90s;
    proxy_buffering off;
    proxy_set_header X-Forwarded-For $remote_addr;
}
```

Pass `--trusted-proxy 127.0.0.1` (the proxy's address as Tallyset sees it; repeatable) and have the
proxy set `X-Forwarded-For` (`proxy_set_header X-Forwarded-For $remote_addr;`). The rate limits,
the login limits and the logs then see each client. Without it they see the proxy for everyone:
ten wrong passwords for `admin` from anywhere would lock every administrator out of the dashboard
for five minutes. Only the last address in the header is believed, the one the proxy added.

Tallyset closes connections that send nothing for 30 s and answers `408` to a request not done in
90 s, but it does not cap how many connections are open. Exposed to the internet, let the proxy cap
them too (nginx: `limit_conn`, `client_body_timeout`, `send_timeout`), and raise the file-descriptor
limit (`LimitNOFILE` in systemd) above the number of instances that long-poll at once.

## Logs, health, metrics

- Logs are JSON lines on standard error, one per request (method, path without query, status,
  duration, client address), never with request bodies, tokens or document values.
- `GET /healthz` answers `ok` while the process runs; `GET /readyz` checks the database.
- `GET /metrics` (administrators; use an API token) serves Prometheus text: request, publish,
  validation, delivery and report counters, consumer and stale gauges, and consumers by adoption
  state of their current version (`tallyset_head_adoption{state=…}`), and rollouts by state
  (`tallyset_rollouts{state=…}`: alert on `paused`, or on `rolled_back` rising).

## Backup and restore

The database is one SQLite file, `tallyset.db`, in the data directory.

- **Backup, while running:** `tallyset admin backup --data /var/lib/tallyset --to /backups/tallyset-$(date +%F).db`
  writes a consistent copy (SQLite `VACUUM INTO`), refuses to overwrite an existing file, then
  runs a full integrity check on the copy and prints what it holds. If the copy fails the check the
  command fails; do not rely on that file.
- **Restore:** stop the server, then `tallyset admin restore --data /var/lib/tallyset --from FILE`.
  It verifies the backup first (integrity and a database schema this version can open), moves the
  current database aside as `tallyset.before-restore-<time>.db`, and puts it back if anything
  fails. It refuses while a server is using the directory.
- **Verify a backup without restoring:** `tallyset doctor --data DIR` on a directory holding it as
  `tallyset.db`, or simply restore into a scratch directory.
- Only one process uses a data directory at a time: the server and `admin restore` hold
  `tallyset.lock`. A second server on the same directory exits with an error.
- Before any schema migration, the server writes `tallyset.db.pre-migration-<N>-<time>` next to the
  database automatically.

## Retention and audit export

Adoption history grows with the fleet: three events per instance per version, and a consumer row
for every instance name ever seen. Prune it on a schedule ([ADR-009](adr/009-retention.md)):

```sh
tallyset admin prune --older-than-days 90 --dry-run   # what would go
tallyset admin prune --older-than-days 90
```

This removes adoption events older than 90 days, instances not seen for 90 days (with their
per-version state) and expired sessions. Versions, schemas, rollouts and the audit log are never
pruned. Each run is recorded and audited, and the database refuses to delete adoption history
newer than a recorded cutoff. The minimum is 31 days. It needs an administrator's API token and a
running server; schedule it with a systemd timer or cron.

To keep the audit log somewhere else as well (a SIEM, object storage), export it incrementally as
JSON Lines, oldest first, and remember the last id:

```sh
last=$(cat audit.last 2>/dev/null)
tallyset audit --export --after "${last:-0}" >> audit.jsonl
tail -n 1 audit.jsonl | jq .id > audit.last
```

## Upgrades

Stop the old version, start the new one on the same data directory. Migrations run at start, in
one transaction each, after the automatic backup above. A database from a *newer* Tallyset is
refused with a message (no downgrade). Read the release notes for anything else.

## Systemd

```ini
[Unit]
Description=Tallyset
After=network-online.target

[Service]
User=tallyset
ExecStart=/opt/tallyset/tallyset serve --data /var/lib/tallyset --web /opt/tallyset/web --listen 0.0.0.0:8470 --tls-cert /etc/tallyset/cert.pem --tls-key /etc/tallyset/key.pem
Restart=on-failure
LimitNOFILE=65536
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/tallyset

[Install]
WantedBy=multi-user.target
```

## Capacity

One process and one SQLite file; there is no clustering. Each waiting long poll holds one connection
and no database work. On a desktop-class machine the server answered 5,000 polls per second and
delivered a publish to 500 waiting instances within 70 ms; see [benchmarks.md](benchmarks.md) to
measure yours. Raise the open-file limit (`LimitNOFILE` in systemd) above the number of instances.
