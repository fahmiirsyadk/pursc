#!/usr/bin/env bash
# Differential fuzzing of the optimizer and reference counting: `fuzz/run.sh FIRST LAST [pursc flags...]`.
#
# For each seed it writes a random program with gen.py, compiles it with purs, runs the JavaScript on Node and
# the native build with --checked, and reports a seed whose output differs from Node's, that crashes, or that
# ends with live cells. Extra flags (for example --llvm) are passed to pursc. Failing programs are kept in
# fuzz/work/failed/SEED.purs. Needs node; purs and the packages in examples/pursc.lock are fetched when
# missing.
set -uo pipefail
cd "$(dirname "$0")/.."
root=$PWD
first=${1:-1}; last=${2:-50}; shift 2 || true
flags=("$@")
pursc=${PURSC:-$root/target/release/pursc}
purs=${PURS:-$HOME/.cache/pursc/purs/0.15.16/purs}
work=${FUZZ_WORK:-$root/fuzz/work}
mkdir -p "$work/src" "$work/failed" "$work/bin"
# `pursc check` in examples fetches purs and the locked packages when they are missing; their globs come from `sources`.
(cd examples && "$pursc" check > /dev/null) || { echo "fuzz: pursc check failed in examples"; exit 1; }
set -f
globs=$(cd examples && "$pursc" sources | grep -v "^$root/examples/")
fails=0
for seed in $(seq "$first" "$last"); do
  python3 fuzz/gen.py "$seed" > "$work/src/Main.purs"
  if ! (cd "$work" && "$purs" compile --codegen corefn,js $globs 'src/**/*.purs' > compile.log 2>&1); then
    echo "seed $seed: purs rejected the program (generator bug)"; cp "$work/src/Main.purs" "$work/failed/$seed.purs"
    grep -m1 -A6 '^Error' "$work/compile.log"; fails=$((fails + 1)); continue
  fi
  expected=$(cd "$work" && node --stack-size=60000 -e "import('./output/Main/index.js').then(m => m.main())" 2>&1)
  if ! "$pursc" "$work/output/Main/corefn.json" -o "$work/bin/fuzz" --checked "${flags[@]}" > "$work/pursc.log" 2>&1; then
    echo "seed $seed: pursc failed"; tail -5 "$work/pursc.log"
    cp "$work/src/Main.purs" "$work/failed/$seed.purs"; fails=$((fails + 1)); continue
  fi
  actual=$(PURSC_STATS=1 timeout 60 "$work/bin/fuzz" 2> "$work/stats.txt"); status=$?
  why=""
  [[ $status -ne 0 ]] && why="exit $status"
  [[ -z $why && "$actual" != "$expected" ]] && why="output differs from Node"
  [[ -z $why ]] && ! grep -q 'live at exit=0 ' "$work/stats.txt" && why="leak: $(grep -o 'live at exit=[0-9]*' "$work/stats.txt")"
  if [[ -n $why ]]; then
    echo "seed $seed: $why"; cp "$work/src/Main.purs" "$work/failed/$seed.purs"
    diff <(echo "$expected") <(echo "$actual") | head -6; grep -v '^\[pursc\] pid=' "$work/stats.txt" | head -4
    fails=$((fails + 1))
  fi
done
echo "fuzz: seeds $first-$last, $fails failed"
[[ $fails -eq 0 ]]
