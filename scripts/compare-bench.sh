#!/usr/bin/env bash
# Runs the cross-language compute & CLI benchmark suite (pursc --release, Node.js, Haskell/GHC, Go, Rust).
# Measures median of 3 runs via /usr/bin/time, verifies byte-for-byte identical stdout and 0 leaks under --checked.
# Outputs a Markdown summary to benchmarks/compute/results.md.
set -euo pipefail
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

NODE=$(find_bin NODE node "*-nodejs-*")
GHC=$(find_bin GHC ghc "*-ghc-*")
GO=$(find_bin GO go "*-go-*")
RUSTC=$(find_bin RUSTC rustc "*-rustc-*")

echo "Tools:"
echo "  pursc: target/release/pursc ($(target/release/pursc --version 2>/dev/null || echo dev))"
[ -n "$NODE" ] && echo "  node:  $($NODE --version)"
[ -n "$GHC" ] && echo "  ghc:   $($GHC --version)"
[ -n "$GO" ] && echo "  go:    $($GO version)"
[ -n "$RUSTC" ] && echo "  rustc: $($RUSTC --version)"

if [ ! -f target/release/pursc ] || [ ! -f target/release/libpursrt.a ]; then
  cargo build --release -q
fi

bin=benchmarks/compute/bin
tmp=benchmarks/compute/tmp
mkdir -p "$bin" "$tmp"

if [ ! -f "$tmp/access.log" ]; then
  python3 - <<'EOF'
routes = ["/api/users", "/api/orders", "/api/items", "/api/search", "/api/auth", "/api/health",
          "/api/metrics", "/api/profile", "/api/cart", "/api/checkout", "/api/events", "/api/reports"]
statuses = ["200", "200", "200", "201", "204", "400", "404", "500"]
with open("benchmarks/compute/tmp/access.log", "w") as f:
    for i in range(200000):
        r = routes[(i * 7 + (i // 13)) % len(routes)]
        s = statuses[(i * 3 + (i // 17)) % len(statuses)]
        f.write(f"2026-12-08T00:00:00Z {r} {s} {(i % 97) + 1}\n")
EOF
fi

(cd benchmarks/compute && ../../target/release/pursc install >/dev/null)
PURS=$(ls "${PURSC_HOME:-$HOME/.cache/pursc}/purs/"*/purs 2>/dev/null | head -1)
(
  cd benchmarks/compute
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

median() { sort -n | sed -n 2p; }
measure() {
  local name=$1 cmd=$2 times=() rss=()
  for _ in 1 2 3; do
    /usr/bin/time -f "%e %M" -o "$bin/time.txt" bash -c "$cmd" > "$bin/$name.out"
    read -r t r < "$bin/time.txt"
    times+=("$t"); rss+=("$r")
  done
  echo "$(printf '%s\n' "${times[@]}" | median) $(printf '%s\n' "${rss[@]}" | median)"
}

out=benchmarks/compute/results.md
{
  echo "# Cross-Language Compute & CLI Benchmarks"
  echo ""
  echo "- pursc: \`$(target/release/pursc --version 2>/dev/null || echo 'dev')\` (\`--release\` / LLVM \`clang -O3\`)"
  [ -n "$GHC" ] && echo "- Haskell: \`$($GHC --version)\` (\`-O2\`)"
  [ -n "$GO" ] && echo "- Go: \`$($GO version)\`"
  [ -n "$RUSTC" ] && echo "- Rust: \`$($RUSTC --version)\` (\`-C opt-level=3\`)"
  [ -n "$NODE" ] && echo "- Node.js: \`$($NODE --version)\`"
  echo ""
  echo "| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |"
  echo "|---|---:|---:|---:|---:|---:|---:|:---:|:---:|"
} > "$out"

check_peer() {
  local prog=$1 label=$2 cmd=$3
  if [ -z "$cmd" ]; then echo "-"; return; fi
  read -r t r < <(measure "${prog}.${label}" "$cmd")
  cmp -s "$bin/${prog}.pursc.out" "$bin/${prog}.${label}.out" || { echo "DIFF($label)" >&2; return 1; }
  echo "$t ($((r / 1024)))"
}

for m in RBTree RBTreeCk Deriv CFold LogStats; do
  target/release/pursc "benchmarks/compute/output/$m/corefn.json" -o "$bin/$m" --release
  target/release/pursc "benchmarks/compute/output/$m/corefn.json" -o "$bin/$m.checked" --release --checked
  read -r pt pr < <(measure "$m.pursc" "$bin/$m")
  PURSC_STATS=1 "$bin/$m.checked" >/dev/null 2> "$bin/$m.stats"
  grep -q "live at exit=0 " "$bin/$m.stats" && leaks=none || { cat "$bin/$m.stats"; leaks=LEAK; exit 1; }

  case $m in
    RBTree)   rs=rbtree.rs;    go_src=rbtree.go;    hs=RBTree.hs ;;
    RBTreeCk) rs=rbtree_ck.rs; go_src=rbtree_ck.go; hs=RBTreeCk.hs ;;
    Deriv)    rs=deriv.rs;     go_src=deriv.go;     hs=Deriv.hs ;;
    CFold)    rs=cfold.rs;     go_src=cfold.go;     hs=CFold.hs ;;
    LogStats) rs=log_stats.rs; go_src=log_stats.go; hs=LogStats.hs ;;
  esac

  rs_col="-"
  if [ -n "$RUSTC" ]; then
    "$RUSTC" -C opt-level=3 "benchmarks/compute/rust/$rs" -o "$bin/$m.rs"
    rs_col=$(check_peer "$m" rs "$bin/$m.rs")
  fi

  go_col="-"
  if [ -n "$GO" ]; then
    "$GO" build -o "$bin/$m.go" "benchmarks/compute/go/$go_src"
    go_col=$(check_peer "$m" go "$bin/$m.go")
  fi

  hs_col="-"
  if [ -n "$GHC" ]; then
    "$GHC" -O2 -outputdir "$tmp/ghc-$m" "benchmarks/compute/haskell/$hs" -o "$bin/$m.hs" >/dev/null
    hs_col=$(check_peer "$m" hs "$bin/$m.hs")
  fi

  node_col="-"
  speedup="-"
  if [ -n "$NODE" ]; then
    read -r nt nr < <(measure "$m.node" "ulimit -s unlimited; $NODE --stack-size=65500 -e \"import('./benchmarks/compute/output/$m/index.js').then(m => m.main())\"")
    cmp -s "$bin/$m.pursc.out" "$bin/$m.node.out" || { echo "DIFF($m node)" >&2; exit 1; }
    node_col="$nt ($((nr / 1024)))"
    speedup=$(awk -v p="$pt" -v n="$nt" 'BEGIN { if (p > 0) printf "%.1fx", n/p; else printf "-" }')
  fi

  echo "| $m | $pt ($((pr / 1024))) | $rs_col | $go_col | $hs_col | $node_col | $speedup | ok | $leaks |" >> "$out"
done

cat "$out"
