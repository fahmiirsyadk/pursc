#!/usr/bin/env bash
# WorkersServer with 1 and 4 workers: a publish reaches the subscribers of every worker, a service called from every
# worker keeps one state, a call to an unknown service fails, and the leader effect runs once. The repeating timer
# the leader starts must not keep the parent alive after SIGTERM, and every worker must exit with 0 live cells.
# Needs: cargo, cc and curl.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && ../../target/release/pursc check)
mkdir -p examples/server/bin
bin=examples/server/bin
target/release/pursc examples/server/output/WorkersServer/corefn.json -o $bin/workers.checked --checked
url=http://127.0.0.1:8080
fail() { echo "$1"; exit 1; }

for w in 1 4; do
  PURSC_WORKERS=$w PURSC_STATS=1 $bin/workers.checked > $bin/workers-out.txt 2> $bin/stats-workers.txt &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  for _ in $(seq 100); do (exec 3<>/dev/tcp/127.0.0.1/8080) 2> /dev/null && break; sleep 0.1; done

  listeners=()
  for i in $(seq 8); do
    curl -sN $url/listen > $bin/listen-$i.txt &
    listeners+=($!)
  done
  for i in $(seq 8); do
    for _ in $(seq 100); do grep -q '^event: pid' $bin/listen-$i.txt && break; sleep 0.1; done
  done
  pids=$(cat $bin/listen-*.txt | grep -A1 '^event: pid' | grep '^data:' | sort -u | wc -l | tr -d ' ')
  if [ $w -gt 1 ] && [ "$(uname)" = Linux ]; then [ "$pids" -ge 2 ] || fail "8 listeners landed on $pids worker"; fi
  [ "$(curl -s $url/say/hello)" = sent ] || fail "/say/hello"
  [ "$(curl -s $url/say/bye)" = sent ] || fail "/say/bye"
  for l in "${listeners[@]}"; do wait $l; done
  for i in $(seq 8); do
    [ "$(grep '^data:' $bin/listen-$i.txt | tail -2 | tr '\n' ' ')" = "data: hello data: bye " ] || fail "workers=$w: listener $i missed a message"
  done

  [ "$(seq 40 | xargs -P 8 -I{} sh -c "echo \$(curl -s $url/add/1)" | sort -n | tr '\n' ' ')" = "$(seq 40 | tr '\n' ' ')" ] || fail "workers=$w: counter totals are not 1..40"
  [ "$(curl -s $url/add/2)" = 42 ] || fail "workers=$w: /add/2"
  [ "$(curl -s $url/missing)" = "call: no service 'missing'" ] || fail "workers=$w: /missing"

  kill -TERM $pid
  wait $pid || fail "workers=$w: exit status $?"
  trap - EXIT
  [ "$(grep -c '^leader$' $bin/workers-out.txt)" = 1 ] || fail "workers=$w: leader ran $(grep -c '^leader$' $bin/workers-out.txt) times"
  [ "$(grep -c "live at exit=0 " $bin/stats-workers.txt)" -eq $w ] || { cat $bin/stats-workers.txt; fail "workers=$w: leak or missing stats"; }
  echo "ok workers=$w ($pids with listeners)"
done
