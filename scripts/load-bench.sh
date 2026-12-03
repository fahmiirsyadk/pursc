#!/usr/bin/env bash
# Load test of examples/server: the pursc binary, the same Server.purs on Node (purs JS output with
# Pursc.HTTP's HTTP.js), and purust's node-es reference server. The server is pinned to cores 0-3, wrk runs
# -t2 on cores 6-7 for D seconds (default 15) per run. Prints and saves CSV to examples/server/bin/load-results.csv.
# Needs: cargo, purs 0.15 and spago on PATH, wrk, node, curl, taskset. Run inside `nix shell nixpkgs#wrk nixpkgs#nodejs_24 nixpkgs#curl`.
set -uo pipefail
cd "$(dirname "$0")/.."
D=${D:-15}
ES=${NODE_ES:-/home/fah/.capy/work/purust-ws/server-js/server.es.mjs}
cargo build --release -q
(cd examples/server && spago build -q)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/Server/corefn.json -o examples/server/bin/server
csv=examples/server/bin/load-results.csv
run() { # variant path conns cmd...
  local v=$1 path=$2 c=$3; shift 3
  taskset -c 0-3 "$@" >/dev/null 2>&1 & local P=$!
  sleep 1.5
  local idle=$(awk '/VmRSS/{print $2}' /proc/$P/status)
  curl -s -o /dev/null http://127.0.0.1:8080$path
  local t0=$(awk '{print $14+$15}' /proc/$P/stat)
  local out=$(taskset -c 6-7 wrk -t2 -c$c -d${D}s --latency http://127.0.0.1:8080$path 2>&1)
  local t1=$(awk '{print $14+$15}' /proc/$P/stat)
  local hwm=$(awk '/VmHWM/{print $2}' /proc/$P/status)
  local thr=$(awk '/Threads/{print $2}' /proc/$P/status)
  kill $P; wait $P 2>/dev/null
  local rps=$(echo "$out" | awk '/Requests\/sec/{print $2}')
  local lat=$(echo "$out" | awk '/^    Latency/{print $2}')
  local p99=$(echo "$out" | awk '/ 99%/{print $2}')
  local err=$(echo "$out" | grep -E "Socket errors|Non-2xx" | tr -s ' ' | tr '\n' ';' | tr ',' ' ')
  local cpu=$(echo "$t0 $t1 $D" | awk '{printf "%.0f", ($2-$1)/100/$3*100}')
  echo "$v,$path,$c,$rps,$lat,$p99,${err:-none},$cpu,$((idle/1024)),$((hwm/1024)),$thr"
  echo "$out" > examples/server/bin/wrk-$v-${path//\//_}-$c.txt
  sleep 2
}
{
  echo "variant,path,conns,req_s,lat_avg,lat_p99,errors,cpu_pct,idle_rss_mb,peak_rss_mb,threads"
  for cfg in "/ 50" "/work 50" "/ 200"; do
    set -- $cfg
    run pursc "$1" "$2" examples/server/bin/server
    run node-same "$1" "$2" node -e "import('./examples/server/output/Server/index.js').then(m => m.main())"
    run node-es "$1" "$2" node "$ES"
  done
} | tee $csv
