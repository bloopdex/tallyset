#!/usr/bin/env bash
# Release smoke test: downloads one published release archive for this machine's platform and checks
# its checksum, contents, permissions and version, then runs it: start, serve the dashboard, sign in,
# stop, verify the database, restart and find the data. Linux x86_64, macOS arm64, Windows (Git Bash).
#
#   scripts/release-smoke.sh 4.0.0
set -euo pipefail

v=$1
port=18572
base="http://127.0.0.1:$port"
export TALLYSET_PASSWORD="release smoke test password"
fail() { echo "FAIL: $*"; [ -f "${log:-}" ] && cat "$log"; exit 1; }

case "$(uname -s)/$(uname -m)" in
  MINGW*/* | MSYS*/*) target=x86_64-pc-windows-msvc ext=zip exe=.exe ;;
  Darwin/arm64) target=aarch64-apple-darwin ext=tar.gz exe= ;;
  Linux/x86_64) target=x86_64-unknown-linux-gnu ext=tar.gz exe= ;;
  *) fail "no release archive for $(uname -s)/$(uname -m)" ;;
esac
sha() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

dir=$(mktemp -d)
archive="tallyset-$v-$target.$ext"
curl -fsSL -o "$dir/$archive" "https://github.com/bloopdex/tallyset/releases/download/v$v/$archive"
curl -fsSL -o "$dir/SHA256SUMS" "https://github.com/bloopdex/tallyset/releases/download/v$v/SHA256SUMS"
(cd "$dir" && grep " $archive\$" SHA256SUMS | sha -c -) || fail "checksum"

if [ "$ext" = tar.gz ]; then tar -xzf "$dir/$archive" -C "$dir"
elif command -v unzip >/dev/null; then unzip -q "$dir/$archive" -d "$dir"
else (cd "$dir" && 7z x -bd "$archive" >/dev/null); fi # GitHub's Windows runners have 7-Zip, not unzip
root="$dir/tallyset-$v-$target"
# Exactly these files; the dashboard's asset names carry a content hash.
found=$(cd "$root" && find . -type f | sed 's/index-[A-Za-z0-9_-]*\./index-H./' | sort | tr '\n' ' ')
want="./CHANGELOG.md ./LICENSE ./README.md ./tallyset$exe ./web/assets/index-H.css ./web/assets/index-H.js ./web/favicon.svg ./web/index.html "
[ "$found" = "$want" ] || fail "archive holds: $found"
bin="$root/tallyset$exe"
[ -z "$exe" ] && { [ -x "$bin" ] || fail "the binary is not executable"; }
command -v file >/dev/null && file "$bin"
[ "$("$bin" --version)" = "tallyset $v" ] || fail "version: $("$bin" --version)"

data="$dir/data"
log="$dir/server.log"
"$bin" admin bootstrap --data "$data" </dev/null >/dev/null || fail "bootstrap"
serve() {
  "$bin" serve --listen "127.0.0.1:$port" --data "$data" --web "$root/web" >>"$log" 2>&1 &
  pid=$!
  for _ in $(seq 100); do curl -fs "$base/healthz" >/dev/null && return; sleep 0.1; done
  fail "the server did not start"
}
stop() {
  kill -TERM "$pid"
  code=0
  wait "$pid" || code=$?
  # A Windows process cannot be sent SIGTERM from Git Bash: it is terminated, as a crash would be.
  if [ -z "$exe" ]; then
    [ "$code" = 0 ] || fail "exit status $code after SIGTERM"
    tail -1 "$log" | grep -q stopping || fail "no orderly shutdown"
  fi
  for _ in $(seq 50); do curl -fs "$base/healthz" >/dev/null || return 0; sleep 0.1; done
  fail "still serving after stop"
}

serve
curl -fs "$base/readyz" >/dev/null || fail "not ready"
curl -fs "$base/" | grep -q '<div id="root">' || fail "no dashboard"
asset=$(curl -fs "$base/" | sed -n 's/.*src="\(\/assets\/[^"]*\.js\)".*/\1/p')
curl -fs "$base$asset" -o /dev/null || fail "dashboard asset $asset"
export TALLYSET_SERVER=$base TALLYSET_TOKEN
TALLYSET_TOKEN=$("$bin" login -u admin) || fail "sign in"
"$bin" -o json project create smoke >/dev/null || fail "write"
stop

"$bin" admin backup --data "$data" --to "$dir/check.db" >/dev/null || fail "the database does not verify after stopping"
serve
"$bin" -o json project list | grep -q '"smoke"' || fail "data lost across a restart"
stop
grep -q "$TALLYSET_PASSWORD" "$log" && fail "the server log holds the password"
echo "ok: $archive ($(uname -s)/$(uname -m))"
