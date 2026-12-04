#!/usr/bin/env bash
# Builds examples/server (Pursc.HTTP on hyper): the synchronous Server and the AsyncServer, each as a --checked binary.
# Each is served with PURSC_MAX_REQUESTS=4 for PURSC_WORKERS=1 and 4. Requests cycle over the routes and check status,
# headers and bodies. Every answer counts toward its worker's 4, /proxy and /par included, so the workers exit by
# themselves once each has answered its share. A request that finds the port closed came after the last worker had
# answered its share, so the requests stop there, and the server's exit status and stats lines then decide. The
# server must exit with one stats line per process, each with 0 live cells.
# Needs: cargo, cc, curl, purs 0.15 and spago on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && spago build -q)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server.checked --checked
target/release/pursc examples/server/output/AsyncServer/corefn.json -o examples/server/bin/async.checked --checked
expect() { # path
  case $1 in
    /|/proxy) printf "Hello, World!" ;;
    /par) printf "Hello, World!Hello, World!" ;;
    /sleep) printf "slept" ;;
    /work*) printf '{"size":2000}' ;;
    /boom|/syncboom) printf "Internal Server Error" ;;
  esac
}
check() { # path
  local body resp status=200
  body=$(expect "$1")
  case $1 in /boom|/syncboom) status=500 ;; esac
  resp=$(curl -si --retry 5 --retry-all-errors --retry-delay 0 "http://127.0.0.1:8080$1" | tr -d "\r") || return $?
  grep -q "^HTTP/1.1 $status " <<< "$resp" || { echo "$1: bad status"; exit 1; }
  [ "$status" = 200 ] && { grep -qi "^content-type: text/plain" <<< "$resp" || { echo "$1: no text/plain header"; exit 1; }; }
  grep -qi "^content-length: ${#body}$" <<< "$resp" || { echo "$1: wrong content-length"; exit 1; }
  [ "$(printf "%s" "$resp" | tail -c "${#body}")" = "$body" ] || { echo "$1: body differs"; exit 1; }
}
serve_and_check() { # binary workers routes...
  local bin=$1 w=$2 stats=$3 i=0 pid
  shift 3
  local routes=("$@")
  PURSC_WORKERS=$w PURSC_MAX_REQUESTS=4 PURSC_STATS=1 $bin 2> $stats &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  for _ in $(seq 100); do (exec 3<>/dev/tcp/127.0.0.1/8080) 2> /dev/null && break; sleep 0.1; done
  while [ "$(grep -c "live at exit" $stats)" -lt "$w" ]; do
    i=$((i + 1))
    [ "$i" -le 400 ] || { echo "$bin workers=$w: requests not answered"; exit 1; }
    check "${routes[$((i % ${#routes[@]}))]}" || { [ $? -eq 7 ] || exit 1; break; }
  done
  wait $pid || { echo "$bin workers=$w: exit status $?"; exit 1; }
  trap - EXIT
  [ "$(grep -c "live at exit=0 " $stats)" -eq "$w" ] || { cat $stats; echo "$bin workers=$w: leak or missing stats"; exit 1; }
  echo "ok: $bin workers=$w answered $i requests, exited by itself, no leaked cells"
}
for w in 1 4; do
  serve_and_check examples/server/bin/server.checked $w examples/server/bin/stats-sync-$w.txt / /work "/work?x=1"
  serve_and_check examples/server/bin/async.checked $w examples/server/bin/stats-async-$w.txt / /work /sleep /proxy /par /boom /syncboom
done
