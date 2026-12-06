#!/usr/bin/env bash
# Builds examples/bench, then runs each program as a pursc binary and on Node (purs JS output): median
# of 3 runs for wall time and peak RSS (/usr/bin/time). Output of both must match, and the --checked
# build must end with 0 live cells. Results: examples/bench/bin/results.md.
# Needs: cargo, cc, node, purs 0.15 and spago on PATH, GNU time at /usr/bin/time.
set -euo pipefail
cd "$(dirname "$0")/.."
BACKEND=""
if [ "${1:-}" = "--llvm" ]; then BACKEND="--llvm"; fi
cargo build --release -q
(cd examples/bench && spago build -q)
mkdir -p examples/bench/bin
bin=examples/bench/bin
median() { sort -n | sed -n 2p; }
measure() {
  local name=$1 cmd=$2 times=() rss=()
  for _ in 1 2 3; do
    /usr/bin/time -f "%e %M" -o $bin/time.txt bash -c "$cmd" > $bin/$name.out
    read -r t r < $bin/time.txt
    times+=("$t"); rss+=("$r")
  done
  echo "$(printf '%s\n' "${times[@]}" | median) $(printf '%s\n' "${rss[@]}" | median)"
}
echo "| program | pursc s | pursc MB | Node s | Node MB | output | leaks |" > $bin/results.md
echo "|---|---|---|---|---|---|---|" >> $bin/results.md
for m in Hello Fib ListOps MapBench RBTree Records NumBench EffBench; do
  target/release/pursc examples/bench/output/$m/corefn.json -o $bin/$m $BACKEND
  target/release/pursc examples/bench/output/$m/corefn.json -o $bin/$m.checked $BACKEND --checked
  read -r pt pr < <(measure "$m.pursc" "$bin/$m")
  read -r nt nr < <(measure "$m.node" "ulimit -s unlimited; node --stack-size=65500 -e \"import('./examples/bench/output/$m/index.js').then(m => m.main())\"")
  cmp -s $bin/$m.pursc.out $bin/$m.node.out && same=ok || same=DIFF
  PURSC_STATS=1 $bin/$m.checked > /dev/null 2> $bin/$m.stats
  grep -q "live at exit=0 " $bin/$m.stats && leaks=none || leaks=LEAK
  echo "| $m | $pt | $((pr / 1024)) | $nt | $((nr / 1024)) | $same | $leaks |" >> $bin/results.md
done
cat $bin/results.md
