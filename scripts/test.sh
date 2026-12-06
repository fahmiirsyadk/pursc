#!/usr/bin/env bash
# Compiles examples/src/Tests.purs, AffTests.purs, ParTests.purs, StringTests.purs, ThrowTests.purs, CycleTests.purs, TrmcTests.purs and IoTests.purs with purs, runs
# each on Node (reference) and as a pursc binary, and diffs the output. --checked also verifies no cell leaks (live at
# exit = 0). IoTests runs in examples/, reads one line of stdin and writes a line to stderr, which is diffed too.
# Needs: cargo, cc, node, purs 0.15 and spago on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
BACKEND=""
if [ "${1:-}" = "--llvm" ]; then BACKEND="--llvm"; fi
cargo build --release -q
(cd examples && spago build -q)
mkdir -p examples/bin
for m in Tests AffTests ParTests StringTests ThrowTests CycleTests TrmcTests; do
  (ulimit -s unlimited; node --stack-size=60000 -e "import('./examples/output/$m/index.js').then(m => m.main())") > examples/bin/expected-$m.txt
  for mode in "" --checked; do
    target/release/pursc examples/output/$m/corefn.json -o examples/bin/$m $BACKEND $mode
    PURSC_STATS=1 examples/bin/$m > examples/bin/actual-$m.txt 2> examples/bin/stats-$m.txt
    diff examples/bin/expected-$m.txt examples/bin/actual-$m.txt
  done
  grep -q "live at exit=0 " examples/bin/stats-$m.txt || { cat examples/bin/stats-$m.txt; echo "$m: leak detected"; exit 1; }
done
m=IoTests
mkdir -p examples/tmp
rm -rf examples/tmp/io-test
(cd examples && ulimit -s unlimited && printf 'from stdin\n' | node --stack-size=60000 -e "import('./output/$m/index.js').then(x => x.main())") > examples/bin/expected-$m.txt 2> examples/bin/expected-$m.err
for mode in "" --checked; do
  rm -rf examples/tmp/io-test
  target/release/pursc examples/output/$m/corefn.json -o examples/bin/$m $BACKEND $mode
  (cd examples && printf 'from stdin\n' | PURSC_STATS=1 ../examples/bin/$m) > examples/bin/actual-$m.txt 2> examples/bin/stats-$m.txt
  diff examples/bin/expected-$m.txt examples/bin/actual-$m.txt
  grep -v '^\[pursc\] pid=' examples/bin/stats-$m.txt > examples/bin/actual-$m.err
  diff examples/bin/expected-$m.err examples/bin/actual-$m.err
done
grep -q "live at exit=0 " examples/bin/stats-$m.txt || { cat examples/bin/stats-$m.txt; echo "$m: leak detected"; exit 1; }
echo "ok: output matches Node, no leaked cells"
