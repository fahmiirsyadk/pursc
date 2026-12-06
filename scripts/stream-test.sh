#!/usr/bin/env bash
# Builds examples/server's StreamServer (Pursc.HTTP's Reply API) as a --checked binary and serves it with
# PURSC_MAX_REQUESTS=3: a server-sent event stream, a chunked body and a WebSocket echo session. The server must
# exit by itself once the WebSocket closes, with 0 live cells.
# Needs: cargo, cc, curl and python3.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && ../../target/release/pursc check)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/StreamServer/corefn.json -o examples/server/bin/stream.checked --checked
stats=examples/server/bin/stats-stream.txt
PURSC_WORKERS=1 PURSC_MAX_REQUESTS=3 PURSC_STATS=1 examples/server/bin/stream.checked 2> $stats &
pid=$!
trap "kill $pid 2>/dev/null || true" EXIT
for _ in $(seq 100); do (exec 3<>/dev/tcp/127.0.0.1/8080) 2> /dev/null && break; sleep 0.1; done
events=$(curl -s http://127.0.0.1:8080/events)
[ "$events" = "$(printf 'event: tick\ndata: one\n\nevent: tick\ndata: two\n\nevent: tick\ndata: three\n\ndata: multi\ndata: line')" ] || { echo "/events: $events"; exit 1; }
[ "$(curl -s http://127.0.0.1:8080/chunks)" = abc ] || { echo "/chunks differs"; exit 1; }
ws=$(python3 scripts/ws-client.py hi bye)
[ "$ws" = "$(printf "HTTP/1.1 101 Switching Protocols\n(1, b'hello')\n(1, b'echo: hi')\n(8, b'')")" ] || { echo "/ws: $ws"; exit 1; }
wait $pid
trap - EXIT
grep -q "live at exit=0 " $stats || { cat $stats; echo "stream server leaked"; exit 1; }
echo "ok: streamed bodies and WebSockets work, no leaked cells"
