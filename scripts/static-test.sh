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
$pursc output/FetchClient/corefn.json -o bin/fetch --checked
check() { # binary cwd
  (cd "$2" && PURSC_WORKERS=1 exec "$1") &
  local pid=$! u=http://127.0.0.1:8080 tag
  trap "kill $pid 2> /dev/null || true" EXIT
  for _ in $(seq 100); do curl -s $u/ > /dev/null && break; sleep 0.1; done
  cmp -s <(curl -s $u/assets/logo.png) public/assets/logo.png || { echo "$1: logo.png differs"; exit 1; }
  tag=$(curl -sI $u/assets/logo.png | tr -d '\r' | sed -n 's/^etag: //Ip')
  [ "$(curl -s -o /dev/null -w '%{http_code}' -H "If-None-Match: $tag" $u/assets/logo.png)" = 304 ] || { echo "$1: no 304"; exit 1; }
  hdr() { local name=$1; shift; curl -sI "$@" | tr -d '\r' | sed -n "s/^$name: //Ip"; }
  [ "$(curl -sI $u/assets/app.js | tr -d '\r' | sed -n 's/^content-length: //Ip')" = "$(wc -c < public/assets/app.js | tr -d ' ')" ] || { echo "$1: HEAD content-length differs"; exit 1; }
  [ "$(curl -sI $u/assets/app.js | tr -d '\r' | sed -n 's/^content-type: //Ip')" = "text/javascript" ] || { echo "$1: app.js type"; exit 1; }
  [ "$(hdr content-type $u/assets/theme.css)" = "text/css" ] || { echo "$1: theme.css type"; exit 1; }
  [ "$(curl -sI $u/assets/theme.css | tr -d '\r' | sed -n 's/^x-content-type-options: //Ip')" = nosniff ] || { echo "$1: no nosniff on a file"; exit 1; }
  [ "$(curl -sI -H "If-None-Match: $(hdr etag $u/assets/theme.css)" $u/assets/theme.css | tr -d '\r' | sed -n 's/^x-content-type-options: //Ip')" = nosniff ] || { echo "$1: no nosniff on a 304"; exit 1; }
  [ "$(hdr vary -H 'Accept-Encoding: gzip' $u/assets/theme.css | tr 'A-Z' 'a-z')" = "accept-encoding" ] || { echo "$1: no vary"; exit 1; }
  [ "$(hdr content-encoding -H 'Accept-Encoding: gzip' $u/assets/theme.css)" = gzip ] || { echo "$1: theme.css uncompressed"; exit 1; }
  [ "$(curl -s --compressed $u/assets/theme.css)" = "$(cat public/assets/theme.css)" ] || { echo "$1: gzip body differs"; exit 1; }
  ! [ "$(hdr etag $u/assets/theme.css)" = "$(hdr etag -H 'Accept-Encoding: gzip' $u/assets/theme.css)" ] || { echo "$1: gzip shares an ETag"; exit 1; }
  [ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Accept-Encoding: gzip' -H "If-None-Match: $(hdr etag -H 'Accept-Encoding: gzip' $u/assets/theme.css)" $u/assets/theme.css)" = 304 ] || { echo "$1: no 304 for gzip"; exit 1; }
  [ "$(hdr content-encoding $u/assets/logo.png)" = "" ] || { echo "$1: a png was compressed"; exit 1; }
  [ "$(curl -s -H 'Accept: text/html' $u/users/7)" = "$(cat public/index.html)" ] || { echo "$1: no index.html for a client route"; exit 1; }
  [ "$(curl -s $u/api/hello)" = "hello from the API" ] || { echo "$1: API unreachable"; exit 1; }
  [ "$(curl -s -d 3 $u/api/greet/Bo)" = '"BoBoBo"' ] || { echo "$1: greet endpoint"; exit 1; }
  [ "$(curl -s -o /dev/null -w '%{http_code}' -d x $u/api/greet/Bo)" = 400 ] || { echo "$1: bad body was not 400"; exit 1; }
  [ "$(curl -s $u/api/self)" = AdaAda ] || { echo "$1: call as a client"; exit 1; }
  [ "$(curl -s --path-as-is -o /dev/null -w '%{http_code}' $u/../src/StaticServer.purs)" = 404 ] || { echo "$1: left public/"; exit 1; }
  python3 -c 'import socket, time; s = socket.socket(); s.bind(("127.0.0.1", 8099)); s.listen(); time.sleep(30)' & local mute=$!
  sleep 0.3
  [ "$(PURSC_STATS=1 bin/fetch 2> bin/stats-fetch.txt)" = "$(printf '200 70 [137,80,78,71,13,10,26,10]\ntimed out after 300.0 ms\n200')" ] || { echo "$1: fetchBytes or timeout"; exit 1; }
  grep -q "live at exit=0 " bin/stats-fetch.txt || { cat bin/stats-fetch.txt; echo "$1: the client leaked"; exit 1; }
  kill $mute
  kill $pid && wait $pid 2> /dev/null || true
  echo "ok: $1"
}
check "$PWD/bin/static" .
check "$PWD/bin/static-embed" "$(mktemp -d)"
