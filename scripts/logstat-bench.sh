#!/usr/bin/env bash
# examples/logstat (a log summarizer: node:readline over a file, string parsing, Map/Set aggregation, JSON output) on
# a generated access log, as a native binary (Cranelift and --release) and on Node from purs's JavaScript. The three
# must print the same report and JSON, and the --checked build must end with 0 live cells. Wall time and peak RSS
# are the median of 5 runs. Results: examples/logstat/bin/results.md.
# Usage: scripts/logstat-bench.sh [lines]   (default 1000000, about 150 MB)
# Needs: cargo, cc, clang, node and python3 on PATH; purs as scripts/corpus.sh finds it.
set -euo pipefail
cd "$(dirname "$0")/.."
lines=${1:-1000000}
cargo build --release -q
pursc=$PWD/target/release/pursc
dir=examples/logstat
bin=$dir/bin
mkdir -p $bin
(
  cd $dir
  $pursc install > /dev/null
  $pursc check > /dev/null # fetches the managed purs if needed
  purs=${PURSC_PURS:-$(ls "${PURSC_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/pursc}"/purs/*/purs 2> /dev/null | head -1)}
  globs=(); while IFS= read -r g; do globs+=("$g"); done < <($pursc sources)  # bash 3.2 on macOS has no mapfile
  "${purs:-purs}" compile --codegen js,corefn --output output "${globs[@]}" > /dev/null
)
$pursc $dir/output/Main/corefn.json -o $bin/logstat
$pursc $dir/output/Main/corefn.json -o $bin/logstat.release --release
$pursc $dir/output/Main/corefn.json -o $bin/logstat.checked --checked

log=$bin/access-$lines.log
[ -f $log ] || python3 - "$lines" > $log <<'PY'
import random, sys
r = random.Random(1)
n = int(sys.argv[1])
routes = [("GET", "/api/items/{}", 30), ("GET", "/api/items", 10), ("POST", "/api/items", 4), ("GET", "/api/users/{}/orders", 8),
          ("PUT", "/api/users/{}", 3), ("GET", "/static/app.{}.js", 12), ("GET", "/health", 20), ("POST", "/login", 3),
          ("GET", "/search?q={}", 6), ("DELETE", "/api/items/{}", 1)]
weights = [w for _, _, w in routes]
agents = ["curl/8.5.0", "Mozilla/5.0 (X11; Linux x86_64) Firefox/133.0", "Go-http-client/1.1", "kube-probe/1.31"]
for i in range(n):
    m, p, _ = r.choices(routes, weights)[0]
    path = p.format(r.randint(1, 50000))
    if r.random() < 0.1 and "?" not in path: path += "?page=" + str(r.randint(1, 9))
    status = r.choices([200, 201, 304, 400, 404, 500, 503], [80, 4, 6, 2, 5, 2, 1])[0]
    size = 0 if status == 304 else int(r.lognormvariate(7, 1.2))
    secs = r.lognormvariate(-4.5, 1.0) * (8 if status >= 500 else 1)
    ip = "10.%d.%d.%d" % (r.randint(0, 3), r.randint(0, 40), r.randint(1, 254))
    t = "12/Dec/2026:%02d:%02d:%02d +0000" % (i * 24 // n, (i // 60) % 60, i % 60)
    print('%s - - [%s] "%s %s HTTP/1.1" %d %d "-" "%s" %.4f' % (ip, t, m, path, status, size, r.choice(agents), secs))
    if i % 100000 == 99999: print("malformed line %d" % i)
PY

# Median wall seconds and peak RSS (MB) of 5 runs of "$@", stdout to $out.
measure() {
  python3 - "$out" "$@" <<'PY'
import os, statistics, subprocess, sys, time
out, cmd = sys.argv[1], sys.argv[2:]
walls, rss = [], []
for _ in range(5):
    with open(out, "w") as f:
        t = time.perf_counter()
        p = subprocess.Popen(cmd, stdout=f)
        _, status, ru = os.wait4(p.pid, 0)
        walls.append(time.perf_counter() - t)
    if status != 0: sys.exit(f"{cmd[0]} exited with {status}")
    rss.append(ru.ru_maxrss / (1048576 if sys.platform == "darwin" else 1024))  # bytes on macOS, KiB on Linux
print(f"{statistics.median(walls):.2f} {statistics.median(rss):.0f}")
PY
}

echo "| variant | report s | report MB | --json s | --json MB |" > $bin/results.md
echo "|---|---:|---:|---:|---:|" >> $bin/results.md
for v in node logstat logstat.release; do
  if [ $v = node ]; then cmd=(node $dir/main.mjs); else cmd=($bin/$v); fi
  out=$bin/$v.txt; read -r t m < <(measure "${cmd[@]}" $log)
  out=$bin/$v.json; read -r jt jm < <(measure "${cmd[@]}" --json $log)
  echo "| $v | $t | $m | $jt | $jm |" >> $bin/results.md
done
for v in logstat logstat.release; do
  cmp $bin/node.txt $bin/$v.txt && cmp $bin/node.json $bin/$v.json || { echo "$v: output differs from Node"; exit 1; }
done
# The same log through standard input, as `zcat access.log.gz | logstat -` reads it.
$bin/logstat - < $log > $bin/stdin.txt
cmp $bin/node.txt $bin/stdin.txt || { echo "logstat -: output from standard input differs"; exit 1; }
PURSC_STATS=1 $bin/logstat.checked $log > /dev/null 2> $bin/stats.txt
grep -q "live at exit=0 " $bin/stats.txt || { cat $bin/stats.txt; echo "logstat --checked: leak"; exit 1; }
echo "$lines lines ($(du -m $log | cut -f1) MB); output matches Node, no leaked cells" >> $bin/results.md
cat $bin/results.md
