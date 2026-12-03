#!/usr/bin/env bash
# Builds examples/server (Pursc.HTTP on hyper), serves it with PURSC_MAX_REQUESTS=4 on a --checked build,
# checks status, headers and bodies of both routes, and requires the process to exit by itself with
# 0 live cells. Needs: cargo, cc, curl, purs 0.15 and spago on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && spago build -q)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server.checked --checked
check() { # path expected-body
  local out
  out=$(curl -si "http://127.0.0.1:8080$1" | tr -d "\r")
  grep -q "^HTTP/1.1 200 OK" <<< "$out" || { echo "$1: bad status"; exit 1; }
  grep -qi "^content-type: text/plain" <<< "$out" || { echo "$1: no text/plain header"; exit 1; }
  grep -qi "^content-length: ${#2}$" <<< "$out" || { echo "$1: wrong content-length"; exit 1; }
  [ "$(printf "%s" "$out" | tail -c "${#2}")" = "$2" ] || { echo "$1: body differs"; exit 1; }
}
PURSC_MAX_REQUESTS=4 PURSC_STATS=1 examples/server/bin/server.checked 2> examples/server/bin/stats.txt &
pid=$!
trap "kill $pid 2>/dev/null || true" EXIT
sleep 1
check / "Hello, World!"
check /work '{"size":2000}'
check "/work?x=1" '{"size":2000}'
check / "Hello, World!"
wait $pid
grep -q "live at exit=0 " examples/server/bin/stats.txt || { cat examples/server/bin/stats.txt; echo "leak detected"; exit 1; }
echo "ok: both routes answer, process exits after 4 requests, no leaked cells"
