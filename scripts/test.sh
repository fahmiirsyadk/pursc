#!/usr/bin/env bash
# Compiles examples/src/Tests.purs with purs, runs it on Node (reference) and as a pursc
# binary, and diffs the output. --checked also verifies no cell leaks (live at exit = 0).
# Needs: cargo, cc, node, purs 0.15 and spago on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples && spago build -q)
mkdir -p examples/bin
(ulimit -s unlimited; node --stack-size=60000 -e 'import("./examples/output/Tests/index.js").then(m => m.main())') > examples/bin/expected.txt
for mode in "" --checked; do
  target/release/pursc examples/output/Tests/corefn.json -o examples/bin/Tests $mode
  PURSC_STATS=1 examples/bin/Tests > examples/bin/actual.txt 2> examples/bin/stats.txt
  diff examples/bin/expected.txt examples/bin/actual.txt
done
grep -q "live at exit=0 " examples/bin/stats.txt || { cat examples/bin/stats.txt; echo "leak detected"; exit 1; }
echo "ok: output matches Node, no leaked cells"
