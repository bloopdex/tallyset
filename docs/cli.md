# `tallyset` command line

One binary: the server, offline administration, and a client for the control plane.

## Global options

| Option | Environment | Meaning |
|---|---|---|
| `--server URL` | `TALLYSET_SERVER` | Server for client commands. A warning is printed for plain HTTP to a non-loopback host. |
| `--token TOKEN` | `TALLYSET_TOKEN` | API token (`tsp_…`). |
| `-o, --output text\|json` | — | `json` prints the API's response for scripts. |
| `-p, --project` | `TALLYSET_PROJECT` | Project, for commands that take one. |
| `-a, --app` | `TALLYSET_APP` | Application. |
| `-e, --env` | `TALLYSET_ENV` | Environment. |

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Success. |
| 1 | Error, including an unreachable server. |
| 2 | Usage: a missing argument, no server or no token. |
| 3 | Invalid: the document or input failed validation (`config validate` exits 3 when the document is invalid). |
| 4 | Conflict: someone else changed it (`--expect-seq` did not match), or there is nothing to change. |
| 5 | Not authenticated, not permitted, or not found. |

## Server and administration

```sh
tallyset serve [--data DIR] [--listen ADDR] [--tls-cert PEM --tls-key PEM] [--web DIR] [--allow-plaintext]
               [--stale-after SECS] [--rate-limit N] [--trusted-proxy IP]... [--max-instances N]
tallyset admin bootstrap [--data DIR] [--username admin]     # password from TALLYSET_PASSWORD or stdin
tallyset admin token --username NAME [--name NAME] [--data DIR]
tallyset admin backup --to FILE [--data DIR]          # verifies the copy it wrote
tallyset admin restore --from FILE [--data DIR]       # server stopped; see operations.md
tallyset doctor [-p P -a A] [--data DIR]              # diagnose this machine, the server and the fleet
```

`--trusted-proxy`: see [operations](operations.md#behind-a-reverse-proxy). `--max-instances` (default
10,000): live instances one application may have in one environment; registering more answers 409
`instance_limit`, so a leaked consumer token cannot flood the database.

## Client

```sh
tallyset login -u NAME                         # password from TALLYSET_PASSWORD or stdin; prints an API token
tallyset project create SLUG [--name N] [--envs development,staging,production]
tallyset project list | show SLUG
tallyset project grant -p P USER ROLE          # viewer | maintainer | approver | owner
tallyset project revoke -p P USER
tallyset app create -p P SLUG
tallyset env create -p P SLUG [--protected]

tallyset schema push -p P -a A FILE -m MESSAGE # JSON or YAML
tallyset schema list -p P -a A
tallyset schema check -p P -a A FILE [--fail-on review|breaking]  # impact of a schema change, nothing stored

tallyset config validate -p P -a A FILE [--schema-version N] [-e E]
tallyset config publish  -p P -a A -e E FILE -m MESSAGE [--expect-seq N] [--schema-version N] [--force]
tallyset config promote  -p P -a A -e E --from ENV (-m MESSAGE | --dry-run) [--from-seq N] [--expect-seq N] [--force]
tallyset config versions -p P -a A -e E [--limit N]
tallyset config show     -p P -a A -e E [SEQ]
tallyset config diff     -p P -a A -e E [--from SEQ] [--to SEQ]
tallyset config compare  -p P -a A FROM_ENV TO_ENV
tallyset config rollback -p P -a A -e E --to SEQ -m MESSAGE [--expect-seq N]

tallyset rollout start -p P -a A -e E FILE -m MESSAGE [--steps 5,25,50,100] [--hold 5m] [--max-failure 5%]
        [--min-confirmed N] [--on-failure rollback|pause] [--select KEY=VALUE]... [--start-at RFC3339] [--expect-seq N] [--force]
tallyset rollout list   -p P -a A -e E
tallyset rollout status -p P -a A -e E [ID] [--wait]
tallyset rollout approve|pause|resume|advance|abort -p P -a A -e E ID

tallyset status    -p P -a A                   # adoption of the current version, per environment
tallyset consumers -p P -a A -e E [--state rejected|failed|stale|…]

tallyset token create --name N [--expires-in-days D]
tallyset token list
tallyset token revoke ID
tallyset token consumer -p P -a A -e E --name N [--expires-in-days D]
tallyset token revoke-consumer -p P ID

tallyset user create NAME [--admin]            # password from TALLYSET_PASSWORD or stdin
tallyset user list | disable NAME | enable NAME
tallyset audit [-p P] [--limit N]
tallyset audit [-p P] --export [--after ID]         # every event, oldest first, as JSON Lines
```

Documents are read as JSON, YAML or TOML by file extension (`.json`, `.yaml`/`.yml`, `.toml`).

### Safe publishing in scripts

```sh
seq=$(tallyset -o json config versions -e production --limit 1 | jq '.versions[0].seq // 0')
tallyset config publish -e production config.yaml -m "$MESSAGE" --expect-seq "$seq"
```

If someone published in between, the command exits 4 and nothing is overwritten.

### Schema changes and running instances

`schema check` compares a candidate schema with the current one and with every current document,
storing nothing. Each change is *compatible*, *review* (old documents may need attention) or
*breaking* (some valid document becomes invalid). In CI:

```sh
tallyset schema check -p shop -a api schema.json --fail-on breaking   # exit 3 on a breaking change
```

Instances report the schema version they were built against. `config validate -e E` and
`config publish` check the document against each of those versions as well as the latest. If a
running instance would reject the document, publish exits 4 and lists them; `--force` publishes
anyway and the audit log records it as `forced_incompatible`.

### Promotion

`config promote -e production --from staging --dry-run` shows the document production would get:
the staging version, except fields the schema marks environment-scoped
(`"x-tallyset-scope": "environment"`), which keep production's values. An array containing such a
field is scoped as a whole, since positions do not match across environments. Without
`--dry-run` it publishes that document as a new version recording where it came from. The
document is validated against the schema version the source version was published with (what
was tested is what is promoted), and checked against running instances like `publish`.
`--from-seq N` refuses if the source has moved on from the version the dry run showed;
`--expect-seq N` does the same for the target.

### Rollouts

`rollout start` publishes a version to a growing share of an environment's instances instead of
all at once ([ADR-008](adr/008-progressive-delivery.md)). Each step gives the new version to that
percentage of the eligible instances (those whose labels match every `--select`); the rest keep
the current version, which stays current until the last step succeeds. Which instances are chosen
is fixed per rollout and instance, so a step only ever adds instances.

A step advances by itself once it has been held for `--hold` and at least `--min-confirmed` of its
instances confirmed the version. If more than `--max-failure` of them reject it or fail their
health check, the rollout rolls back (everyone is told the starting content again, published as a
new version) or, with `--on-failure pause`, pauses. An instance that took the new version and then stopped
reporting without confirming it counts as failed. `--min-confirmed` counts confirmations across the
rollout so far; each later step is gated by its hold, which gives its new instances time to fail. While a rollout is open, publish, rollback and
promote in that environment are refused (exit 4).

```sh
tallyset rollout start -e production config.yaml -m "raise timeout" --steps 10,50,100 --hold 15m
tallyset rollout status -e production --wait   # exit 0 when completed, 1 if aborted, rolled back or paused
```

In a protected environment, someone other than the person who started it approves it, and resume
and advance need an approver. `advance` also resumes a paused rollout. `abort` ends a rollout and returns everyone to the starting content.

### `tallyset doctor`

Checks, in order: the transport (TLS or loopback), whether the server answers, its database, the
token, client and server versions, clock skew, and, with `-p -a`, the schema and the fleet (stale,
rejected and failed instances). With `--data DIR` it also checks a data directory on this machine,
read-only and safe while the server runs: a full integrity check and a summary, whether a server is
using it, and leftover pre-migration and pre-restore copies. Each
line is `ok`, `warn` or `fail`; any `fail` exits 1. It prints no token or document values.
