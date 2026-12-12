#!/usr/bin/env bash
# The dev loop on examples/server's NotesApi: `pursc watch run` is started, then the script edits a string in the
# handler N times and measures, for each edit, the time from saving the file to the first response that shows it.
# A client requests /health every 10 ms throughout and counts the requests that failed (refused or cut off) while
# the server was replaced. Prints the median and worst save-to-response time and the failed requests.
# Usage: scripts/dev-loop-bench.sh [edits]   (default 10)
set -euo pipefail
cd "$(dirname "$0")/.."
edits=${1:-10}
cargo build --release -q
pursc=$PWD/target/release/pursc
work=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$work"' EXIT
cp -r examples/server/src "$work/"
perl -pe "s|path: ../../lib/|path: $PWD/lib/|; s|^  dependencies:|  run:\\n    main: NotesApi\\n  dependencies:|" examples/server/spago.yaml > "$work/spago.yaml"
cp examples/server/pursc.lock "$work/" 2> /dev/null || true
src=$work/src/NotesApi.purs
port=$((20000 + RANDOM % 20000))
(cd "$work" && PURSC_PORT=$port exec "$pursc" watch run > watch.log 2>&1) &
for _ in $(seq 600); do curl -sf "http://127.0.0.1:$port/health" > /dev/null && break; sleep 0.1; done
curl -sf "http://127.0.0.1:$port/health" > /dev/null || { cat "$work/watch.log"; echo "the server never came up"; exit 1; }
python3 - "$port" "$src" "$edits" <<'PY'
import http.client, os, statistics, sys, threading, time
port, src, edits = int(sys.argv[1]), sys.argv[2], int(sys.argv[3])
failed, stop = [0, 0], threading.Event()
def get():
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        c.request("GET", "/health"); return c.getresponse().read().decode()
    finally:
        c.close()
def load():
    while not stop.is_set():
        failed[1] += 1
        try: get()
        except Exception: failed[0] += 1
        time.sleep(0.01)
threading.Thread(target=load, daemon=True).start()
text, key, times = open(src).read(), '"ok"', []
for i in range(1, edits + 1):
    new = f'"ok{i}"'
    time.sleep(1.5)
    t = time.perf_counter()
    with open(src, "w") as f: f.write(text.replace(key, new))
    while True:
        try:
            if new in get(): break
        except Exception: pass
        if time.perf_counter() - t > 60: sys.exit(f"edit {i} never showed up")
        time.sleep(0.005)
    times.append(time.perf_counter() - t)
    text, key = text.replace(key, new), new
stop.set(); time.sleep(0.05)
print(f"save to response: median {statistics.median(times):.2f} s, worst {max(times):.2f} s over {edits} edits")
print(f"failed requests while restarting: {failed[0]} of {failed[1]}")
PY
