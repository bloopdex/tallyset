#!/usr/bin/env bash
# Smoke test of the container image: unprivileged user, plain HTTP refused by default, bootstrap,
# serve behind an (assumed) proxy, the dashboard and a signed-in API call, data kept across restarts.
#
#   docker build -t tallyset:test . && scripts/image-test.sh tallyset:test
set -euo pipefail
img=$1
name=tallyset-image-test-$$
port=18572
export TALLYSET_PASSWORD="image test password, long enough"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; docker volume rm "$name" >/dev/null 2>&1 || true' EXIT
fail() { echo "FAIL: $*"; exit 1; }

[ "$(docker image inspect --format '{{.Config.User}}' "$img")" = "65532:65532" ] || fail "the image does not run as an unprivileged user"
docker run --rm -e TALLYSET_PASSWORD -v "$name:/data" "$img" admin bootstrap </dev/null >/dev/null

# Without TLS or --allow-plaintext the server refuses to listen on 0.0.0.0.
set +e
refused=$(timeout 30 docker run --rm -v "$name:/data" "$img" 2>&1)
code=$?
set -e
[ "$code" -ne 0 ] && [ "$code" -ne 124 ] && echo "$refused" | grep -q "refusing to serve plain HTTP" || fail "plain HTTP was not refused ($code): $refused"

serve() {
  docker run -d --name "$name" -v "$name:/data" -p "127.0.0.1:$port:8470" "$img" serve --allow-plaintext >/dev/null
  for _ in $(seq 100); do curl -fs "http://127.0.0.1:$port/healthz" >/dev/null && return; sleep 0.2; done
  docker logs "$name"; fail "the server did not start"
}
serve
curl -fs "http://127.0.0.1:$port/" | grep -q "<title>Tallyset" || fail "no dashboard"
token=$(docker run --rm --network host -e TALLYSET_PASSWORD "$img" login -u admin --server "http://127.0.0.1:$port" 2>/dev/null)
api() { curl -fs -H "authorization: Bearer $token" -H "content-type: application/json" "$@"; }
api -d '{"slug":"shop"}' "http://127.0.0.1:$port/api/v1/projects" >/dev/null
docker rm -f "$name" >/dev/null
serve
api "http://127.0.0.1:$port/api/v1/projects" | grep -q '"shop"' || fail "data lost across a restart"
echo "ok: $img"
