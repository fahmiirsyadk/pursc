#!/usr/bin/env bash
# StaticServer: Pursc.HTTP.Static.spa over examples/server/public in front of an API route, from disk and from a
# binary built with --embed public that runs in another directory. Needs: cargo, cc and curl.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
pursc=$PWD/target/release/pursc
cd examples/server
$pursc check > /dev/null
$pursc output/StaticServer/corefn.json -o bin/static
$pursc output/StaticServer/corefn.json -o bin/static-embed --embed public
check() { # binary cwd
  (cd "$2" && PURSC_WORKERS=1 exec "$1") &
  local pid=$! u=http://127.0.0.1:8080 tag
  trap "kill $pid 2> /dev/null || true" EXIT
  for _ in $(seq 100); do curl -s $u/ > /dev/null && break; sleep 0.1; done
  cmp -s <(curl -s $u/assets/logo.png) public/assets/logo.png || { echo "$1: logo.png differs"; exit 1; }
  tag=$(curl -sI $u/assets/logo.png | tr -d '\r' | sed -n 's/^etag: //Ip')
  [ "$(curl -s -o /dev/null -w '%{http_code}' -H "If-None-Match: $tag" $u/assets/logo.png)" = 304 ] || { echo "$1: no 304"; exit 1; }
  [ "$(curl -s -H 'Accept: text/html' $u/users/7)" = "$(cat public/index.html)" ] || { echo "$1: no index.html for a client route"; exit 1; }
  [ "$(curl -s $u/api/hello)" = "hello from the API" ] || { echo "$1: API unreachable"; exit 1; }
  [ "$(curl -s -d 3 $u/api/greet/Bo)" = '"BoBoBo"' ] || { echo "$1: greet endpoint"; exit 1; }
  [ "$(curl -s -o /dev/null -w '%{http_code}' -d x $u/api/greet/Bo)" = 400 ] || { echo "$1: bad body was not 400"; exit 1; }
  [ "$(curl -s $u/api/self)" = AdaAda ] || { echo "$1: call as a client"; exit 1; }
  [ "$(curl -s --path-as-is -o /dev/null -w '%{http_code}' $u/../src/StaticServer.purs)" = 404 ] || { echo "$1: left public/"; exit 1; }
  kill $pid && wait $pid 2> /dev/null || true
  echo "ok: $1"
}
check "$PWD/bin/static" .
check "$PWD/bin/static-embed" "$(mktemp -d)"
