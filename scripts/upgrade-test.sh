#!/usr/bin/env bash
# Upgrade test: data written by each earlier release is opened by the build under test, migrated, and
# still served; then the new build writes to it. Linux x86_64, or Windows under Git Bash.
#
#   scripts/upgrade-test.sh target/debug/tallyset 1.0.0 2.0.0
set -euo pipefail

new=$(realpath "$1")
shift
export TALLYSET_PASSWORD="upgrade test password, long enough"
port=18571
base="http://127.0.0.1:$port"
pid=
# The release archives' platform; Git Bash on Windows uses the Windows archive.
case "$(uname -s)" in
  MINGW* | MSYS*) target=x86_64-pc-windows-msvc ext=zip exe=.exe ;;
  *) target=x86_64-unknown-linux-gnu ext=tar.gz exe= ;;
esac

serve() { # binary, data directory
  "$1" serve --listen "127.0.0.1:$port" --data "$2" >>"$2.log" 2>&1 &
  pid=$!
  for _ in $(seq 100); do curl -fs "$base/healthz" >/dev/null && return; sleep 0.1; done
  echo "server did not start"; cat "$2.log"; exit 1
}
stop() { kill "$pid"; wait "$pid" 2>/dev/null || true; }
fail() { echo "FAIL: $*"; exit 1; }

for v in "$@"; do
  echo "== from $v"
  dir=$(mktemp -d)
  archive="tallyset-$v-$target.$ext"
  curl -fsSL -o "$dir/$archive" "https://github.com/bloopdex/tallyset/releases/download/v$v/$archive"
  curl -fsSL -o "$dir/SHA256SUMS" "https://github.com/bloopdex/tallyset/releases/download/v$v/SHA256SUMS"
  (cd "$dir" && grep " $archive\$" SHA256SUMS | sha256sum -c -)
  if [ "$ext" = zip ]; then unzip -q "$dir/$archive" -d "$dir"; else tar -xzf "$dir/$archive" -C "$dir"; fi
  old="$dir/tallyset-$v-$target/tallyset$exe"
  "$old" --version | grep -q "$v" || fail "the $v archive does not hold $v"
  data="$dir/data"

  # Written by the old release: a project, a schema, two versions, an instance that confirmed the second.
  "$old" admin bootstrap --data "$data" </dev/null >/dev/null
  serve "$old" "$data"
  export TALLYSET_SERVER=$base TALLYSET_TOKEN
  TALLYSET_TOKEN=$("$old" login -u admin)
  t() { "$1" -o json "${@:2}"; }
  t "$old" project create shop >/dev/null
  t "$old" app create -p shop api >/dev/null
  printf '{"type":"object","properties":{"port":{"type":"integer"},"key":{"type":"string","x-tallyset-secret":true}}}' >"$dir/s.json"
  t "$old" schema push -p shop -a api "$dir/s.json" -m first >/dev/null
  printf '{"port":1,"key":"secret://env/KEY"}' >"$dir/v1.json"
  printf '{"port":2,"key":"secret://env/KEY"}' >"$dir/v2.json"
  t "$old" config publish -p shop -a api -e production "$dir/v1.json" -m one >/dev/null
  t "$old" config publish -p shop -a api -e production "$dir/v2.json" -m two >/dev/null
  consumer=$(t "$old" token consumer -p shop -a api -e production --name fleet | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
  auth=(-H "authorization: Bearer $consumer" -H "content-type: application/json")
  curl -fs "${auth[@]}" -d '{"instance_id":"web-1","schema_version":1}' "$base/dist/v1/register" >/dev/null
  desired=$(curl -fs "${auth[@]}" "$base/dist/v1/desired?instance=web-1&wait=0")
  vid=$(echo "$desired" | sed -n 's/.*"version_id":\([0-9]*\).*/\1/p')
  hash=$(echo "$desired" | sed -n 's/.*"content_hash":"\([^"]*\)".*/\1/p')
  for state in delivered applied confirmed; do
    curl -fs "${auth[@]}" -d "{\"instance_id\":\"web-1\",\"version_id\":$vid,\"content_hash\":\"$hash\",\"state\":\"$state\"}" "$base/dist/v1/report" >/dev/null
  done
  stop

  # Opened by the build under test: everything is there, and it can write.
  serve "$new" "$data"
  t "$new" config versions -p shop -a api -e production | grep -Eq '"seq": ?2' || fail "versions lost"
  t "$new" config show -p shop -a api -e production | grep -Eq '"port": ?2' || fail "the current version changed"
  t "$new" consumers -p shop -a api -e production | grep -Eq '"head_state": ?"confirmed"' || fail "adoption lost"
  t "$new" audit -p shop | grep -q 'version.published' || fail "audit lost"
  curl -fs "${auth[@]}" "$base/dist/v1/desired?instance=web-1&have=$vid&wait=0" -o /dev/null -w '%{http_code}' | grep -q 204 || fail "the instance would be sent its version again"
  t "$new" config publish -p shop -a api -e production "$dir/v1.json" -m three >/dev/null
  t "$new" rollout start -p shop -a api -e production "$dir/v2.json" -m four --hold 1h >/dev/null
  t "$new" rollout abort -p shop -a api -e production 1 >/dev/null
  t "$new" doctor -p shop -a api >/dev/null || fail "doctor reports a failure"
  stop
  case $v in 1.* | 2.*) ls "$data"/tallyset.db.pre-migration-1-* >/dev/null || fail "no backup before the migration" ;; esac
  "$new" admin backup --data "$data" --to "$dir/after.db" >/dev/null
  echo "ok: $v → $("$new" --version)"
done
