#!/usr/bin/env bash
# StreamServer's Reply API and backpressure, with a 256 KiB send buffer and a 1 MiB body and message cap. The server must
# exit once its 15 requests are done, with 0 live cells. Needs: cargo, cc and curl.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && ../../target/release/pursc check)
mkdir -p examples/server/bin
target/release/pursc examples/server/output/StreamServer/corefn.json -o examples/server/bin/stream.checked --checked
target/release/pursc examples/server/output/UploadServer/corefn.json -o examples/server/bin/upload.checked --checked
stats=examples/server/bin/stats-stream.txt
out=examples/server/bin/stream-out
PURSC_WORKERS=1 PURSC_MAX_REQUESTS=15 PURSC_HEADER_TIMEOUT_MS=1000 PURSC_SEND_BUFFER=262144 PURSC_MAX_BODY=1048576 PURSC_STATS=1 examples/server/bin/stream.checked 2> $stats &
pid=$!
trap "kill $pid 2>/dev/null || true" EXIT
for _ in $(seq 100); do (exec 3<>/dev/tcp/127.0.0.1/8080) 2> /dev/null && break; sleep 0.1; done

fail() { echo "$1"; exit 1; }
upgrade() {
  exec 3<>/dev/tcp/127.0.0.1/8080
  printf 'GET %s HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n' "$1" >&3
}
read_all() {
  rm -f $out.timeout
  cat <&3 > $out & local c=$!
  (sleep 20; kill $c 2> /dev/null && touch $out.timeout) & local w=$!
  wait $c || true
  kill $w 2> /dev/null || true
  exec 3<&-
}
size() { wc -c < $out | tr -d ' '; }
ends_with_close() { [ "$(tail -c 2 $out | od -An -tx1 | tr -d ' \n')" = 8800 ]; }

events=$(curl -s http://127.0.0.1:8080/events)
[ "$events" = "$(printf 'event: tick\ndata: one\n\nevent: tick\ndata: two\n\nevent: tick\ndata: three\n\ndata: multi\ndata: line')" ] || fail "/events: $events"
[ "$(curl -s http://127.0.0.1:8080/chunks)" = abc ] || fail "/chunks differs"
[ "$(curl -s http://127.0.0.1:8080/users/7)" = "user 7" ] || fail "/users/7 differs"
[ "$(curl -s http://127.0.0.1:8080/users/x)" = "Hello, World!" ] || fail "/users/x did not fall back"
big=$(head -c 2097152 /dev/zero | curl -s -o /dev/null -w '%{http_code}' --data-binary @- http://127.0.0.1:8080/users/7) || true
[ "$big" = 413 ] || fail "a body over PURSC_MAX_BODY got $big, not 413"

upgrade /ws
printf '\x81\x82\0\0\0\0hi\x81\x83\0\0\0\0bye' >&3
read_all
[ "$(tail -c 19 $out | od -An -tx1)" = "$(printf '\x81\x05hello\x81\x08echo: hi\x88\x00' | od -An -tx1)" ] || fail "/ws echo differs"

exec 3<>/dev/tcp/127.0.0.1/8080
read_all
[ ! -e $out.timeout ] && [ "$(size)" = 0 ] || fail "a connection that never sends a request outlived PURSC_HEADER_TIMEOUT_MS"

[ "$(curl -s --limit-rate 4M http://127.0.0.1:8080/download | wc -c | tr -d ' ')" = 16777216 ] || fail "/download was cut off"
[ "$(curl -s http://127.0.0.1:8080/flood | wc -c | tr -d ' ')" -lt 67108864 ] || fail "/flood was not cut off"

h2="curl -s --http2-prior-knowledge"
[ "$($h2 http://127.0.0.1:8080/events)" = "$events" ] || fail "/events differs over HTTP/2"
[ "$($h2 --parallel -w '%{http_version}' -o /dev/null -o /dev/null http://127.0.0.1:8080/chunks http://127.0.0.1:8080/users/7)" = 22 ] || fail "two streams on one HTTP/2 connection"
[ "$($h2 --limit-rate 4M http://127.0.0.1:8080/download | wc -c | tr -d ' ')" = 16777216 ] || fail "/download was cut off over HTTP/2"
[ "$($h2 http://127.0.0.1:8080/flood | wc -c | tr -d ' ')" -lt 67108864 ] || fail "/flood was not cut off over HTTP/2"

upgrade /ws-download
sleep 1
read_all
ends_with_close && [ "$(size)" -gt $((256 * 65546)) ] || fail "/ws-download was cut off after $(size) bytes"

upgrade /ws-flood
sleep 1
read_all
! ends_with_close && [ "$(size)" -lt $((1024 * 65546)) ] || fail "/ws-flood was not dropped"

upgrade /ws
{ printf '\x81\xff\0\0\0\0\0\x20\0\0\0\0\0\0'; head -c 2097152 /dev/zero; } >&3 2> /dev/null || true
read_all
[ ! -e $out.timeout ] || fail "an oversized message did not close its socket"

wait $pid
trap - EXIT
grep -q "live at exit=0 " $stats || { cat $stats; fail "stream server leaked"; }

# UploadServer: serveBody hands each body over unread; readChunk takes it at the handler's pace, past PURSC_MAX_BODY.
PURSC_WORKERS=1 PURSC_MAX_REQUESTS=9 PURSC_MAX_BODY=1048576 PURSC_STATS=1 examples/server/bin/upload.checked 2> $stats &
pid=$!
trap "kill $pid 2>/dev/null || true" EXIT
for _ in $(seq 100); do (exec 3<>/dev/tcp/127.0.0.1/8080) 2> /dev/null && break; sleep 0.1; done
u=http://127.0.0.1:8080
[ "$(head -c 67108864 /dev/zero | curl -s --data-binary @- $u/count)" = "bytes 67108864" ] || fail "/count of 64 MiB differs"
[ "$(head -c 67108864 /dev/zero | curl -s --http2-prior-knowledge --data-binary @- $u/count)" = "bytes 67108864" ] || fail "/count over HTTP/2 differs"
[ "$(printf 'h\xc3\xa9llo \xe2\x9c\x93' | curl -s -H 'Transfer-Encoding: chunked' --data-binary @- $u/echo)" = "héllo ✓" ] || fail "/echo differs"
case "$(head -c 1048576 /dev/zero | curl -s --data-binary @- $u/first)" in "first "[1-9]*) ;; *) fail "/first did not answer from its first chunk" ;; esac
[ "$(curl -s -X POST $u/count)" = "bytes 0" ] || fail "an empty body was not 0 bytes"
[ "$(curl -s -d x $u/other)" = 'unread, body ""' ] || fail "serveBody filled in body"
# Multipart: a field, a file, a file of near-boundaries, an empty file; a quoted boundary; a body cut mid-part.
seq 1 300000 > $out.seq
for _ in $(seq 5000); do printf -- '--------\r\n--x\r\n\r\n'; done > $out.odd
: > $out.empty
form=$(curl -s -F 'title=héllo' -F "file=@$out.seq;filename=seq.txt;type=text/csv" -F "odd=@$out.odd;filename=odd.bin" -F "none=@$out.empty;filename=e" $u/form)
[ "$form" = "$(printf 'title - text/plain héllo\nfile seq.txt text/csv 1988895 60376\nodd odd.bin application/octet-stream 85000 4154\nnone e application/octet-stream 0 0')" ] || fail "/form: $form"
[ "$(curl -s -H 'Content-Type: multipart/form-data; boundary="q b"' --data-binary $'--q b\r\nContent-Disposition: form-data; name="a"\r\n\r\n1\r\n--q b--\r\n' $u/form)" = "a - text/plain 1" ] || fail "a quoted boundary"
[ "$(curl -s -H 'Content-Type: multipart/form-data; boundary=zz' --data-binary $'--zz\r\nContent-Disposition: form-data; name="a"\r\n\r\ncut' $u/form)" = "multipart: the body ended inside a part" ] || fail "a body cut mid-part"
wait $pid
trap - EXIT
grep -q "live at exit=0 " $stats || { cat $stats; fail "upload server leaked"; }
echo "ok: streamed bodies, WebSockets, backpressure and streamed uploads work, no leaked cells"
