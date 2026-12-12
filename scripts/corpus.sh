#!/usr/bin/env bash
# Conformance corpus: each package in corpus/packages.txt is cloned at its tag, its dependencies are installed by
# `pursc install` (package set 77.10.1) and it is compiled by purs 0.15.16 to JavaScript and CoreFn, and its test Main
# is compiled by pursc, run, compared with Node, and run again from a --checked build to count leaked cells.
# One row per package goes to corpus/results.md. Missing foreigns come from `pursc --list-missing`, which lists
# every reachable missing foreign, and the histogram across packages is printed at the end.
# Usage: scripts/corpus.sh [--check] [package...]
#   --check  compare each row's compiles / output / exit code / leaks columns with corpus/expected.tsv and exit 1
#            on any difference (CI runs this). After an intended change, copy corpus/bin/actual.tsv over it.
# Needs: cargo, cc, git, python3 and node on PATH. purs is $PURSC_PURS, else the copy pursc manages (fetched by
# `pursc check` in a scratch project when it is missing), else purs on PATH.
set -uo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
pursc=$PWD/target/release/pursc
check=0
if [ "${1:-}" = --check ]; then check=1; shift; fi
purs_bin() {
  [ -n "${PURSC_PURS:-}" ] && { echo "$PURSC_PURS"; return; }
  local home=${PURSC_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/pursc} p
  p=$(ls "$home"/purs/*/purs 2> /dev/null | head -1)
  if [ -z "$p" ] && ! command -v purs > /dev/null; then
    local scratch; scratch=$(mktemp -d)
    $pursc init "$scratch/p" > /dev/null && (cd "$scratch/p" && $pursc check > /dev/null 2>&1)
    rm -rf "$scratch"
    p=$(ls "$home"/purs/*/purs 2> /dev/null | head -1)
  fi
  echo "${p:-purs}"
}
PURS=$(purs_bin)
mkdir -p corpus/src corpus/bin
rows=corpus/bin/rows.tsv
: > $rows
now() { date +%s.%N; }
secs() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.2f", b - a }'; }
first_error() { grep -m1 -E '^(Error|Error:|\[ERROR)' "$1" | sed -E 's/^Error: //; s/^\[ERROR [^]]*\] //; s/^in main: //' | cut -c1-120; }

# spago.yaml for the package: its bower dependencies, and its bower devDependencies plus any extra test dependencies.
# The package is built under its own name, so a dependency on itself is dropped.
gen_spago() { # dir name extra
  python3 - "$1" "$2" "$3" <<'EOF'
import json, sys
d, name, extra = sys.argv[1], sys.argv[2], sys.argv[3].split(',')
bower = json.load(open(f'{d}/bower.json'))
strip = lambda ks: [k.removeprefix('purescript-') for k in ks if k != 'purescript-prim']
deps = [x for x in strip(bower.get('dependencies', {})) if x != name]
test = []
for x in strip(list(bower.get('devDependencies', {})) + [x for x in extra if x]):
    if x not in deps and x != name and x not in test: test.append(x)
items = lambda xs: ''.join(f'\n      - {x}' for x in xs) if xs else ' []'
print(f"package:\n  name: {name}\n  dependencies:{items(deps)}\n  test:\n    main: Test.Main\n    dependencies:{items(test)}\nworkspace:\n  packageSet:\n    registry: 77.10.1")
EOF
}

# Tests that write files (node-fs makes tmp/ and a symlink there) must not see an earlier run's files, or a run
# that stopped early fails the next one. Everything git doesn't track is removed except the build.
fresh() { git -C "$1" clean -fdxq -e output -e spago.yaml -e pursc.lock; }

node_run() { # dir: the test Main on Node, as test.sh runs it
  (cd "$1" && ulimit -s unlimited && timeout 120 node --stack-size=60000 -e "import('./output/Test.Main/index.js').then(m => m.main())")
}

row() { # name url tag extra
  local name=$1 url=$2 tag=$3 extra=$4 dir=corpus/src/$1 bin=corpus/bin/$1
  local corefn=$dir/output/Test.Main/corefn.json compiles match exit leaks ctime ptime ntime t0 t1 code missing=0 err ffi=""
  [ -d corpus/ffi/$name ] && ffi="--ffi corpus/ffi/$name/ffi.yaml"
  rm -rf $bin && mkdir -p $bin
  if [ ! -d $dir ]; then
    git clone -q --depth 1 --branch "$tag" "$url" $dir 2> $bin/clone.log || { echo -e "$name\tclone failed\t-\t-\t-\t-\t-\t-\t-" >> $rows; return; }
  fi
  [ -d $dir/test ] || { echo -e "$name\tno test/ directory at $tag\t-\t-\t-\t-\t-\t-\t-" >> $rows; return; }
  gen_spago $dir $name "$extra" > $dir/spago.yaml || { echo -e "$name\tno bower.json\t-\t-\t-\t-\t-\t-\t-" >> $rows; return; }
  if ! (cd $dir && $pursc install && mapfile -t globs < <($pursc sources) && $PURS compile --codegen js,corefn --output output "${globs[@]}") > $bin/build.log 2>&1; then
    err=$(first_error $bin/build.log)
    echo -e "$name\tbuild failed: ${err:-see build.log}\t-\t-\t-\t-\t-\t-\t-" >> $rows
    return
  fi
  if [ ! -f $corefn ]; then
    echo -e "$name\tno test/Test/Main.purs at $tag\t-\t-\t-\t-\t-\t-\t-" >> $rows
    return
  fi
  $pursc $corefn -o $bin/list --list-missing $ffi > $bin/missing.txt 2> $bin/list.log && missing=$(wc -l < $bin/missing.txt) || missing=aborted
  t0=$(now); $pursc $corefn -o $bin/pursc $ffi > /dev/null 2> $bin/compile.log; code=$?; t1=$(now)
  ctime=$(secs $t0 $t1)
  if [ $code -ne 0 ]; then
    compiles="no: $(first_error $bin/compile.log)"
    echo -e "$name\t$compiles\t-\t-\t-\t$ctime\t-\t-\t$missing" >> $rows
    return
  fi
  compiles=yes
  fresh $dir; t0=$(now); (cd $dir && timeout 120 ../../../$bin/pursc) > $bin/pursc.out 2> /dev/null; code=$?; t1=$(now)
  ptime=$(secs $t0 $t1)
  fresh $dir; t0=$(now); node_run $dir > $bin/node.out 2> /dev/null; local ncode=$?; t1=$(now)
  ntime=$(secs $t0 $t1)
  cmp -s $bin/pursc.out $bin/node.out && match=yes || match=no
  [ $code -eq $ncode ] && exit=yes || exit=no
  fresh $dir; $pursc $corefn -o $bin/checked --checked $ffi > /dev/null 2>&1 && (cd $dir && PURSC_STATS=1 timeout 120 ../../../$bin/checked) > /dev/null 2> $bin/stats.txt
  if grep -q "live at exit=0 " $bin/stats.txt; then leaks=none; elif ! grep -q "live at exit=" $bin/stats.txt; then leaks="no stats"; else leaks=$(grep -o "live at exit=[-0-9]*" $bin/stats.txt | cut -d= -f2)" live"; k=$(grep -o "caught throws [0-9]*" $bin/stats.txt | cut -d' ' -f3); [ "${k:-0}" -gt 0 ] && leaks="$leaks after $k caught throws"; fi
  echo -e "$name\t$compiles\t$match\t$exit\t$leaks\t$ctime\t$ptime\t$ntime\t$missing" >> $rows
}

while IFS=$' \t' read -r name url tag extra; do
  case $name in '' | \#*) continue ;; esac
  if [ $# -gt 0 ] && [[ " $* " != *" $name "* ]]; then continue; fi
  echo "== $name" >&2
  row "$name" "$url" "$tag" "${extra:-}"
  tail -1 $rows | cut -f1-2 >&2
done < corpus/packages.txt

{
  echo "| package | compiles | output matches Node | exit code matches | leaks | pursc compile s | pursc run s | Node run s | missing foreigns |"
  echo "|---|---|---|---|---|---|---|---|---|"
  awk -F'\t' '{ printf "| %s | %s | %s | %s | %s | %s | %s | %s | %s |\n", $1, $2, $3, $4, $5, $6, $7, $8, $9 }' $rows
} > corpus/results.md
cat corpus/results.md
echo
echo "Missing foreigns across packages (count, foreign):"
for f in corpus/bin/*/missing.txt; do sort -u "$f"; done | sort | uniq -c | sort -rn | head -40 | tee corpus/bin/histogram.txt

# The columns that must not change: package, compiles, output matches, exit code matches, leaks. Times and the
# missing-foreign count are left out, since they vary by machine and shrink as foreigns are added.
cut -f1-5 $rows > corpus/bin/actual.tsv
if [ $check -eq 1 ]; then
  expected=corpus/expected.tsv
  if [ $# -gt 0 ]; then
    expected=corpus/bin/expected.tsv
    grep -E "^($(echo "$*" | tr ' ' '|'))"$'\t' corpus/expected.tsv > $expected
  fi
  if ! diff -u $expected corpus/bin/actual.tsv; then
    echo "corpus: rows differ from corpus/expected.tsv (- expected, + now); build logs are in corpus/bin/<package>/" >&2
    exit 1
  fi
  echo "corpus: all rows match corpus/expected.tsv"
fi
