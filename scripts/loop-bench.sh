#!/usr/bin/env bash
# examples/src/LoopBench.purs: each Effect/ST loop kernel (forE, whileE, untilE, foreachE, ST.for with ST.foreach)
# run on its own as a native binary (Cranelift, and --release with LLVM) and on Node from purs's JavaScript.
# All three must print the same result, and the --checked build must end with 0 live cells. Wall time is the median
# of 5 runs; cells are what the --checked build allocates (PURSC_STATS). Results: examples/bin/loop-results.md.
# Usage: scripts/loop-bench.sh
# Needs: cargo, cc, clang, node and python3 on PATH; purs as scripts/corpus.sh finds it.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
pursc=$PWD/target/release/pursc
(
  cd examples
  $pursc install > /dev/null
  $pursc check > /dev/null # fetches the managed purs if needed
  purs=${PURSC_PURS:-$(ls "${PURSC_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/pursc}"/purs/*/purs 2> /dev/null | head -1)}
  globs=(); while IFS= read -r g; do globs+=("$g"); done < <($pursc sources)  # bash 3.2 on macOS has no mapfile
  "${purs:-purs}" compile --codegen js,corefn --output output "${globs[@]}" > /dev/null
)
bin=examples/bin
mkdir -p $bin
corefn=examples/output/LoopBench/corefn.json
$pursc $corefn -o $bin/LoopBench
$pursc $corefn -o $bin/LoopBench.release --release
$pursc $corefn -o $bin/LoopBench.checked --checked

# Median wall seconds of 5 runs of "$@", stdout to $out.
measure() {
  python3 - "$out" "$@" <<'PY'
import statistics, subprocess, sys, time
out, cmd = sys.argv[1], sys.argv[2:]
walls = []
for _ in range(5):
    with open(out, "w") as f:
        t = time.perf_counter()
        subprocess.run(cmd, stdout=f, check=True)
        walls.append(time.perf_counter() - t)
print("%.2f" % statistics.median(walls))
PY
}

node_main="import('./examples/output/LoopBench/index.js').then(m => m.main())"
{
  echo "| Kernel | Cranelift s | LLVM --release s | Node s | Cells (--checked) | Output | Leaks |"
  echo "|---|---:|---:|---:|---:|:---:|:---:|"
} > $bin/loop-results.md
status=0
for k in for while until foreach st; do
  out=$bin/loop-$k.cranelift.txt; cl=$(measure $bin/LoopBench $k)
  out=$bin/loop-$k.release.txt; rl=$(measure $bin/LoopBench.release $k)
  out=$bin/loop-$k.node.txt; nd=$(measure node --stack-size=60000 -e "$node_main" -- $k)
  PURSC_STATS=1 $bin/LoopBench.checked $k > $bin/loop-$k.checked.txt 2> $bin/loop-$k.stats
  cells=$(grep -o 'allocated=[0-9]*' $bin/loop-$k.stats | cut -d= -f2)
  same=ok
  for v in cranelift release checked; do cmp -s $bin/loop-$k.node.txt $bin/loop-$k.$v.txt || same=DIFF; done
  grep -q "live at exit=0 " $bin/loop-$k.stats && leaks=none || leaks=LEAK
  [ $same = ok ] && [ $leaks = none ] || status=1
  echo "| $k | $cl | $rl | $nd | $cells | $same | $leaks |" >> $bin/loop-results.md
done
cat $bin/loop-results.md
exit $status
