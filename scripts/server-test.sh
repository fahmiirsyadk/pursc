#!/usr/bin/env bash
# Builds examples/server (Pursc.HTTP on hyper), then serves it with PURSC_MAX_REQUESTS=4 on a --checked build for
# PURSC_WORKERS=1 and PURSC_WORKERS=4. Requests alternate between both routes and check status, headers and bodies.
# Each worker's last answer carries Connection: close, so the requests stop once every worker has answered its 4,
# and the server must then exit by itself with one stats line per process, each with 0 live cells.
# Needs: cargo, cc, curl, purs 0.15 and spago on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && spago build -q)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server.checked --checked
check() { # path expected-body
  resp=$(curl -si --retry 5 --retry-all-errors "http://127.0.0.1:8080$1" | tr -d "\r")
  grep -q "^HTTP/1.1 200 OK" <<< "$resp" || { echo "$1: bad status"; exit 1; }
  grep -qi "^content-type: text/plain" <<< "$resp" || { echo "$1: no text/plain header"; exit 1; }
  grep -qi "^content-length: ${#2}$" <<< "$resp" || { echo "$1: wrong content-length"; exit 1; }
  [ "$(printf "%s" "$resp" | tail -c "${#2}")" = "$2" ] || { echo "$1: body differs"; exit 1; }
}
serve_and_check() { # workers
  local w=$1 stats=examples/server/bin/stats-$1.txt closed=0 i=0 pid
  PURSC_WORKERS=$w PURSC_MAX_REQUESTS=4 PURSC_STATS=1 examples/server/bin/server.checked 2> $stats &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  sleep 1
  while [ "$closed" -lt "$w" ]; do
    i=$((i + 1))
    [ "$i" -le 400 ] || { echo "workers=$w: requests not answered"; exit 1; }
    case $((i % 3)) in
      0) check / "Hello, World!" ;;
      1) check /work '{"size":2000}' ;;
      2) check "/work?x=1" '{"size":2000}' ;;
    esac
    grep -qi "^connection: close" <<< "$resp" && closed=$((closed + 1))
  done
  wait $pid
  trap - EXIT
  [ "$(grep -c "live at exit=0 " $stats)" -eq "$w" ] || { cat $stats; echo "workers=$w: leak or missing stats"; exit 1; }
  echo "ok: workers=$w answered $i requests, exited by itself, no leaked cells"
}
serve_and_check 1
serve_and_check 4
