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
               [--stale-after SECS] [--rate-limit N]
tallyset admin bootstrap [--data DIR] [--username admin]     # password from TALLYSET_PASSWORD or stdin
tallyset admin token --username NAME [--name NAME] [--data DIR]
tallyset admin backup --to FILE [--data DIR]
```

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

tallyset config validate -p P -a A FILE [--schema-version N]
tallyset config publish  -p P -a A -e E FILE -m MESSAGE [--expect-seq N] [--schema-version N]
tallyset config versions -p P -a A -e E [--limit N]
tallyset config show     -p P -a A -e E [SEQ]
tallyset config diff     -p P -a A -e E [--from SEQ] [--to SEQ]
tallyset config compare  -p P -a A FROM_ENV TO_ENV
tallyset config rollback -p P -a A -e E --to SEQ -m MESSAGE [--expect-seq N]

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
```

Documents are read as JSON, YAML or TOML by file extension (`.json`, `.yaml`/`.yml`, `.toml`).

### Safe publishing in scripts

```sh
seq=$(tallyset -o json config versions -e production --limit 1 | jq '.versions[0].seq // 0')
tallyset config publish -e production config.yaml -m "$MESSAGE" --expect-seq "$seq"
```

If someone published in between, the command exits 4 and nothing is overwritten.
