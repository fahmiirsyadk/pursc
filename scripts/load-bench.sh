#!/usr/bin/env bash
# Load test of examples/server. The synchronous Server.purs: pursc with PURSC_WORKERS=1 and 4, the same program on Node
# (examples/server/main.mjs, Pursc.HTTP's HTTP.js) with one process and with 4 workers through node:cluster, and
# purust's node-es reference server when NODE_ES names it. Then the AsyncServer.purs (serveAff) on the same four
# variants, with routes that await: /sleep holds each request for 10 ms, /proxy fetches the server's own /. Each server is pinned to cores 0-3 and wrk runs -t2 on cores 6-7 for D seconds (default 15) per
# run. CPU and RSS cover the whole process tree; PSS comes from smaps_rollup. Prints and saves CSV to
# examples/server/bin/load-results.csv.
# Needs: cargo, purs 0.15 and spago on PATH, wrk, node, curl, taskset. Run inside `nix shell nixpkgs#wrk nixpkgs#nodejs_24 nixpkgs#curl`.
set -uo pipefail
cd "$(dirname "$0")/.."
D=${D:-15}
ES=${NODE_ES:-}
cargo build --release -q
(cd examples/server && spago build -q)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server
target/release/pursc examples/server/output/AsyncServer/corefn.json -o examples/server/bin/async
csv=examples/server/bin/load-results.csv
tree() { # pid, then every descendant
  local c
  echo "$1"
  for c in $(awk -v p="$1" '{ i = index($0, ") "); split(substr($0, i + 2), f, " "); if (f[2] == p) print $1 }' /proc/[0-9]*/stat 2>/dev/null); do tree "$c"; done
}
tree_rss() { # summed VmRSS in MB
  local s=0 p v
  for p in $(tree "$1"); do v=$(awk '/VmRSS/{print $2}' /proc/$p/status 2>/dev/null); s=$((s + ${v:-0})); done
  echo $((s / 1024))
}
tree_pss() { # summed Pss in MB
  local s=0 p v
  for p in $(tree "$1"); do v=$(awk '/^Pss:/{print $2}' /proc/$p/smaps_rollup 2>/dev/null); s=$((s + ${v:-0})); done
  echo $((s / 1024))
}
tree_ticks() { # summed user and system clock ticks
  local s=0 p v
  for p in $(tree "$1"); do v=$(awk '{ i = index($0, ") "); split(substr($0, i + 2), f, " "); print f[12] + f[13] }' /proc/$p/stat 2>/dev/null); s=$((s + ${v:-0})); done
  echo $s
}
sample() { # pid file: "rss pss procs" every 0.5 s while the process lives
  while kill -0 "$1" 2>/dev/null; do echo "$(tree_rss "$1") $(tree_pss "$1") $(tree "$1" | wc -l)" >> "$2"; sleep 0.5; done
}
run() { # variant path conns cmd...
  local v=$1 path=$2 c=$3; shift 3
  taskset -c 0-3 "$@" >/dev/null 2>&1 & local P=$!
  sleep 1.5
  local idle=$(tree_rss $P)
  curl -s -o /dev/null http://127.0.0.1:8080$path
  local t0=$(tree_ticks $P)
  local samples=$(mktemp)
  sample $P $samples & local S=$!
  local out=$(taskset -c 6-7 wrk -t2 -c$c -d${D}s --latency http://127.0.0.1:8080$path 2>&1)
  local t1=$(tree_ticks $P)
  kill $S 2>/dev/null; wait $S 2>/dev/null
  local peak_rss=$(awk 'BEGIN{m=0} $1>m{m=$1} END{print m}' $samples)
  local peak_pss=$(awk 'BEGIN{m=0} $2>m{m=$2} END{print m}' $samples)
  local procs=$(awk 'BEGIN{m=0} $3>m{m=$3} END{print m}' $samples)
  rm -f $samples
  kill $(tree $P) 2>/dev/null; wait $P 2>/dev/null
  local rps=$(echo "$out" | awk '/Requests\/sec/{print $2}')
  local lat=$(echo "$out" | awk '/^    Latency/{print $2}')
  local p99=$(echo "$out" | awk '/ 99%/{print $2}')
  local err=$(echo "$out" | grep -E "Socket errors|Non-2xx" | tr -s ' ' | tr '\n' ';' | tr ',' ' ')
  local cpu=$(echo "$t0 $t1 $D" | awk '{printf "%.0f", ($2-$1)/100/$3*100}')
  echo "$v,$path,$c,$rps,$lat,$p99,${err:-none},$cpu,$procs,$idle,$peak_rss,$peak_pss"
  echo "$out" > examples/server/bin/wrk-$v-${path//\//_}-$c.txt
  sleep 2
}
{
  echo "variant,path,conns,req_s,lat_avg,lat_p99,errors,cpu_pct,procs,idle_rss_mb,peak_rss_mb,peak_pss_mb"
  for cfg in "/ 50" "/work 50" "/ 200"; do
    set -- $cfg
    run pursc-1 "$1" "$2" env PURSC_WORKERS=1 examples/server/bin/server
    run pursc-4 "$1" "$2" env PURSC_WORKERS=4 examples/server/bin/server
    run node-1 "$1" "$2" node examples/server/main.mjs
    run node-cluster4 "$1" "$2" env PURSC_WORKERS=4 node examples/server/main.mjs
    if [ -n "$ES" ]; then run node-es "$1" "$2" node "$ES"; fi
  done
  for cfg in "/ 50" "/sleep 200" "/proxy 50"; do
    set -- $cfg
    run async-pursc-1 "$1" "$2" env PURSC_WORKERS=1 examples/server/bin/async
    run async-pursc-4 "$1" "$2" env PURSC_WORKERS=4 examples/server/bin/async
    run async-node-1 "$1" "$2" node examples/server/main-async.mjs
    run async-node-cluster4 "$1" "$2" env PURSC_WORKERS=4 node examples/server/main-async.mjs
  done
} | tee $csv
