#!/usr/bin/env bash
# Times the example programs as pursc binaries vs Node (purs JS output): wall time and peak RSS.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples && spago build -q)
mkdir -p examples/bin
for m in Fib RBTree; do
  target/release/pursc examples/output/$m/corefn.json -o examples/bin/$m --time
  /usr/bin/time -f "$m pursc: %e s, %M KB" examples/bin/$m > /dev/null
  /usr/bin/time -f "$m node:  %e s, %M KB" node --stack-size=65500 -e "import('./examples/output/$m/index.js').then(m => m.main())" > /dev/null
done
