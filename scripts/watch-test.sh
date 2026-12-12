#!/usr/bin/env bash
# `pursc watch run` on a small HTTP server (DevMain imports DevLib), edited the ways a session does: the handler's
# text, a dependency's value, a dependency's interface, a type error and its fix, and a new module. Each edit must
# show in the next responses, the type error must leave the old build serving, and a client requesting every 10 ms
# throughout must see no failed request. At least one edit must have been compiled by `purs ide` alone. Then a program that doesn't serve must run again after an edit.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
pursc=$PWD/target/release/pursc
work=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$work"' EXIT
mkdir -p "$work/server/src" "$work/cli"
perl -pe "s|path: ../../lib/|path: $PWD/lib/|; s|^  dependencies:|  run:\\n    main: DevMain\\n  dependencies:|" examples/server/spago.yaml > "$work/server/spago.yaml"
cat > "$work/server/src/DevLib.purs" <<'PURS'
module DevLib where

greeting :: String
greeting = "hello"
PURS
cat > "$work/server/src/DevMain.purs" <<'PURS'
module DevMain where

import Prelude

import Data.Int as Int
import Data.Maybe (fromMaybe)
import Effect (Effect)
import Node.Process (lookupEnv)
import Pursc.HTTP (serve)
import DevLib (greeting)

main :: Effect Unit
main = do
  port <- fromMaybe 8080 <<< (_ >>= Int.fromString) <$> lookupEnv "PURSC_PORT"
  serve port \_ -> pure { status: 200, headers: [], body: greeting <> " 0" }
PURS
port=$((20000 + RANDOM % 20000))
(cd "$work/server" && PURSC_DEV_LOG=1 PURSC_PORT=$port exec "$pursc" watch run > watch.log 2>&1) &
for _ in $(seq 900); do curl -sf "http://127.0.0.1:$port/" > /dev/null && break; sleep 0.1; done
python3 - "$port" "$work/server" <<'PY'
import http.client, sys, threading, time
port, dir = int(sys.argv[1]), sys.argv[2]
failed, total, stop = [0], [0], threading.Event()
def get():
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        c.request("GET", "/"); return c.getresponse().read().decode()
    finally:
        c.close()
def load():
    while not stop.is_set():
        total[0] += 1
        try: get()
        except Exception: failed[0] += 1
        time.sleep(0.01)
def edit(name, old, new):
    path = f"{dir}/src/{name}.purs"
    text = open(path).read()
    assert old in text, (name, old)
    open(path, "w").write(text.replace(old, new))
def expect(body, what):
    t = time.time()
    while time.time() - t < 120:
        if get() == body: print(f"ok: {what} ({time.time() - t:.2f} s)"); return
        time.sleep(0.02)
    print(open(f"{dir}/watch.log").read()); sys.exit(f"{what}: never answered {body!r}, last {get()!r}")
expect("hello 0", "first build")
threading.Thread(target=load, daemon=True).start()
edit("DevMain", '" 0"', '" 1"'); expect("hello 1", "the handler's text")
edit("DevLib", '"hello"', '"hi"'); expect("hi 1", "a dependency's value")
edit("DevLib", 'greeting = "hi"', 'greeting = "hey"\n\nextra :: Int\nextra = 1'); expect("hey 1", "a dependency's interface")
edit("DevMain", '" 1"', '" 2" <> 3')
time.sleep(4)
assert get() == "hey 1", "a build that fails must leave the old one serving"
assert "Could not match type" in open(f"{dir}/watch.log").read(), "the type error is printed"
print("ok: a type error leaves the old build serving")
edit("DevMain", '" 2" <> 3', '" 2"'); expect("hey 2", "the fix")
open(f"{dir}/src/DevNew.purs", "w").write('module DevNew where\n\nsuffix :: String\nsuffix = "!"\n')
edit("DevMain", "import DevLib (greeting)", "import DevLib (greeting)\nimport DevNew (suffix)")
edit("DevMain", '" 2"', '" 3" <> suffix'); expect("hey 3!", "a new module")
stop.set(); time.sleep(0.05)
assert "same interface=true" in open(f"{dir}/watch.log").read(), "no edit took the purs ide path"
print(f"failed requests: {failed[0]} of {total[0]}")
sys.exit(1 if failed[0] else 0)
PY
kill %1; wait %1 2>/dev/null || true

# A program that doesn't serve runs again on each edit.
(cd "$work/cli" && "$pursc" init > /dev/null 2>&1)
(cd "$work/cli" && exec "$pursc" watch run > watch.log 2>&1) &
for _ in $(seq 900); do grep -q "Hello, world!" "$work/cli/watch.log" && break; sleep 0.1; done
sed -i.bak 's/Hello, world!/Hello again!/' "$work/cli/src/Main.purs"
for _ in $(seq 600); do grep -q "Hello again!" "$work/cli/watch.log" && break; sleep 0.1; done
grep -q "Hello again!" "$work/cli/watch.log" || { cat "$work/cli/watch.log"; echo "the CLI program did not run again"; exit 1; }
echo "ok: a program that doesn't serve runs again"
