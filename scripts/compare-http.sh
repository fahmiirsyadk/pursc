#!/usr/bin/env bash
# Runs the cross-language HTTP server benchmark (pursc --release, Go, Rust hyper/tokio, Node.js).
# Pins each server to cores 0-3 and runs wrk on cores 6-7 (-t2 -c50 -d10s --latency) on / and /work.
# Samples whole-process-tree Peak PSS and Peak RSS, checks response bodies, and writes benchmarks/http/results.md.
set -uo pipefail
cd "$(dirname "$0")/.."

find_bin() {
  local env_name=$1 cmd=$2 nix_glob=$3
  local cur="${!env_name:-}"
  if [ -n "$cur" ] && [ -x "$cur" ]; then echo "$cur"; return; fi
  if command -v "$cmd" >/dev/null 2>&1; then command -v "$cmd"; return; fi
  local found
  found=$(ls -d /nix/store/$nix_glob/bin/$cmd 2>/dev/null | grep -v '\.drv' | head -n 1 || true)
  echo "$found"
}

GO=$(find_bin GO go "*-go-*")
CARGO=$(find_bin CARGO cargo "*-cargo-*")
NODE=$(find_bin NODE node "*-nodejs-*")
WRK=$(find_bin WRK wrk "*-wrk-*")

[ -n "$WRK" ] || { echo "wrk not found (set WRK=...)" >&2; exit 1; }

if [ ! -f target/release/pursc ] || [ ! -f target/release/libpursrt.a ]; then
  cargo build --release -q
fi

bin=benchmarks/http/bin
mkdir -p "$bin"

(cd examples/server && ../../target/release/pursc install >/dev/null && ../../target/release/pursc check >/dev/null)
PURS=$(ls "${PURSC_HOME:-$HOME/.cache/pursc}/purs/"*/purs 2>/dev/null | head -1)
(
  cd examples/server
  globs=()
  while IFS= read -r g; do globs+=("$g"); done < <(python3 -c '
import json, os
home = os.path.join(os.environ.get("PURSC_HOME", os.path.expanduser("~/.cache/pursc")), "pkg")
lock = json.load(open("pursc.lock"))
for name, info in lock["packages"].items():
    print(os.path.join(home, name + "-" + info["version"], "src/**/*.purs"))
')
  "$PURS" compile --codegen js,corefn "src/**/*.purs" "${globs[@]}" >/dev/null 2>&1
)

target/release/pursc examples/server/output/Server/corefn.json -o "$bin/pursc-server" --release
pursc_mb=$(awk -v b="$(stat -c%s "$bin/pursc-server")" 'BEGIN { printf "%.1f", b/1048576 }')

go_mb="-"
if [ -n "$GO" ]; then
  "$GO" build -ldflags="-s -w" -o "$bin/go-server" benchmarks/http/go/main.go
  go_mb=$(awk -v b="$(stat -c%s "$bin/go-server")" 'BEGIN { printf "%.1f", b/1048576 }')
fi

rust_mb="-"
if [ -n "$CARGO" ]; then
  (cd benchmarks/http/rust && "$CARGO" build --release -q) || (cd benchmarks/http/rust && "$CARGO" build --release --offline -q)
  strip -o "$bin/rust-server" benchmarks/http/rust/target/release/pursc-http-bench 2>/dev/null || cp benchmarks/http/rust/target/release/pursc-http-bench "$bin/rust-server"
  rust_mb=$(awk -v b="$(stat -c%s "$bin/rust-server")" 'BEGIN { printf "%.1f", b/1048576 }')
fi

D=${D:-10}

tree() {
  local c
  echo "$1"
  for c in $(awk -v p="$1" '{ i = index($0, ") "); split(substr($0, i + 2), f, " "); if (f[2] == p) print $1 }' /proc/[0-9]*/stat 2>/dev/null); do tree "$c"; done
}
tree_rss() {
  local s=0 p v
  for p in $(tree "$1"); do v=$(awk '/VmRSS/{print $2}' /proc/$p/status 2>/dev/null); s=$((s + ${v:-0})); done
  echo $((s / 1024))
}
tree_pss() {
  local s=0 p v
  for p in $(tree "$1"); do v=$(awk '/^Pss:/{print $2}' /proc/$p/smaps_rollup 2>/dev/null); s=$((s + ${v:-0})); done
  echo $((s / 1024))
}
sample() {
  while kill -0 "$1" 2>/dev/null; do echo "$(tree_rss "$1") $(tree_pss "$1")" >> "$2"; sleep 0.25; done
}
wait_free() {
  for _ in $(seq 50); do
    if ! (exec 3<>/dev/tcp/127.0.0.1/8080) 2>/dev/null; then return 0; fi
    exec 3>&- 2>/dev/null || true
    sleep 0.1
  done
}

out=benchmarks/http/results.md
{
  echo "# Cross-Language HTTP Benchmarks"
  echo ""
  echo "4 workers/threads pinned to cores 0-3; \`wrk -t2 -c50 -d${D}s --latency\` on cores 6-7."
  echo ""
  echo "- pursc: \`$(target/release/pursc --version 2>/dev/null || echo 'dev')\` (\`--release\`, \`PURSC_WORKERS=4\`, binary ${pursc_mb} MB)"
  [ -n "$GO" ] && echo "- Go: \`$($GO version)\` (\`GOMAXPROCS=4\`, binary ${go_mb} MB)"
  [ -n "$CARGO" ] && echo "- Rust: \`$(rustc --version)\` (\`hyper\` + \`tokio\`, 4 threads, binary ${rust_mb} MB)"
  [ -n "$NODE" ] && echo "- Node.js: \`$($NODE --version)\` (\`node:cluster\`, \`PURSC_WORKERS=4\`)"
  echo ""
  echo "| Variant | Route | Req/s | p50 | p99 | Peak PSS | Peak RSS | Errors |"
  echo "|---|---|---:|---:|---:|---:|---:|---|"
} > "$out"

run_one() {
  local label=$1 path=$2 expected=$3; shift 3
  wait_free
  taskset -c 0-3 "$@" >/dev/null 2>&1 &
  local P=$!
  for _ in $(seq 50); do
    if (exec 3<>/dev/tcp/127.0.0.1/8080) 2>/dev/null; then exec 3>&- 2>/dev/null || true; break; fi
    sleep 0.1
  done
  sleep 0.5
  local body
  body=$(curl -sf "http://127.0.0.1:8080$path" || true)
  if [ "$body" != "$expected" ]; then
    echo "ERROR: $label $path expected '$expected', got '$body'" >&2
    kill $(tree "$P") 2>/dev/null || true; wait "$P" 2>/dev/null || true
    exit 1
  fi
  local samples
  samples=$(mktemp)
  sample "$P" "$samples" &
  local S=$!
  local wrk_out
  wrk_out=$(taskset -c 6-7 "$WRK" -t2 -c50 -d"${D}s" --latency "http://127.0.0.1:8080$path" 2>&1)
  kill "$S" 2>/dev/null || true; wait "$S" 2>/dev/null || true
  local peak_rss peak_pss
  peak_rss=$(awk 'BEGIN{m=0} $1>m{m=$1} END{print m}' "$samples")
  peak_pss=$(awk 'BEGIN{m=0} $2>m{m=$2} END{print m}' "$samples")
  rm -f "$samples"
  kill $(tree "$P") 2>/dev/null || true; wait "$P" 2>/dev/null || true
  local rps p50 p99 err
  rps=$(echo "$wrk_out" | awk '/Requests\/sec/{print $2}')
  p50=$(echo "$wrk_out" | awk '/ 50%/{print $2}')
  p99=$(echo "$wrk_out" | awk '/ 99%/{print $2}')
  err=$(echo "$wrk_out" | grep -E "Socket errors|Non-2xx" | tr -s ' ' | tr '\n' ';' | sed 's/;$//')
  echo "| $label | \`$path\` | $rps | $p50 | $p99 | ${peak_pss} MB | ${peak_rss} MB | ${err:-none} |" >> "$out"
}

for cfg in "/|Hello, World!" "/work|{\"size\":2000}"; do
  path=${cfg%%|*}
  expected=${cfg#*|}
  run_one "pursc (4 workers)" "$path" "$expected" env PURSC_WORKERS=4 "$bin/pursc-server"
  [ -n "$GO" ] && run_one "Go (net/http)" "$path" "$expected" env GOMAXPROCS=4 "$bin/go-server"
  [ -n "$CARGO" ] && run_one "Rust (hyper/tokio)" "$path" "$expected" "$bin/rust-server"
  [ -n "$NODE" ] && run_one "Node.js (4 workers)" "$path" "$expected" env PURSC_WORKERS=4 "$NODE" examples/server/main.mjs
done

cat "$out"
