#!/usr/bin/env bash
# pursc-pg through ProdApi (--checked) against PostgreSQL 16 that only accepts TLS with scram-sha-256. CRUD runs over
# sslmode=verify-full with a private CA and channel_binding=require; sslmode=require must connect without a CA;
# a host-name mismatch under verify-full, an unknown CA under verify-ca and sslmode=disable must fail. Every run
# must exit by itself with 0 live cells, and the pool must replace connections the server drops. Needs: cargo, cc, curl, docker and openssl.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q
(cd examples/server && ../../target/release/pursc install && ../../target/release/pursc check)
mkdir -p examples/server/bin
bin=examples/server/bin/prodapi.checked
stats=examples/server/bin/stats-pg.txt
target/release/pursc examples/server/output/ProdApi/corefn.json -o $bin --checked

certs=$(mktemp -d)
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=pursc-test-ca -keyout $certs/ca.key -out $certs/ca.crt 2> /dev/null
openssl req -newkey rsa:2048 -nodes -subj /CN=localhost -keyout $certs/server.key -out $certs/server.csr 2> /dev/null
openssl x509 -req -in $certs/server.csr -CA $certs/ca.crt -CAkey $certs/ca.key -CAcreateserial -days 1 \
  -extfile <(printf 'subjectAltName=DNS:localhost') -out $certs/server.crt 2> /dev/null
printf 'local all all trust\nhostssl all all all scram-sha-256\nhostnossl all all all reject\n' > $certs/pg_hba.conf
chmod 755 $certs
chmod 644 $certs/*
docker rm -f pursc-pg-test > /dev/null 2>&1 || true
docker run -d --name pursc-pg-test -p 55432:5432 -e POSTGRES_PASSWORD=postgres -v $certs:/certs:ro postgres:16-alpine sh -c '
  install -o postgres -m 600 /certs/server.key /certs/server.crt /certs/pg_hba.conf /tmp/ &&
  exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tmp/server.crt -c ssl_key_file=/tmp/server.key -c hba_file=/tmp/pg_hba.conf' > /dev/null
trap "docker rm -f pursc-pg-test > /dev/null; rm -rf $certs" EXIT
for _ in $(seq 120); do docker exec pursc-pg-test pg_isready -q -h 127.0.0.1 -U postgres && break; sleep 0.5; done

fail() { echo "$1"; exit 1; }
api() { # method path [curl args...] -> "status body"
  local m=$1 p=$2
  shift 2
  curl -s -w ' %{http_code}' -X $m -H 'Authorization: Bearer dev-token' "$@" "http://127.0.0.1:8080$p"
}
serve() { # requests database-url
  PURSC_WORKERS=1 PURSC_MAX_REQUESTS=$1 PURSC_STATS=1 DATABASE_URL=$2 $bin > /dev/null 2> $stats &
  pid=$!
  for _ in $(seq 100); do (exec 3<>/dev/tcp/127.0.0.1/8080) 2> /dev/null && break; sleep 0.1; done
}
done_ok() { # label
  wait $pid || fail "$1: exit status $?"
  grep -q "live at exit=0 " $stats || { cat $stats; fail "$1: leak or missing stats"; }
  echo "ok: $1"
}
db=postgres://postgres:postgres@

serve 6 "${db}localhost:55432/postgres?sslmode=verify-full&sslrootcert=$certs/ca.crt&channel_binding=require"
created=$(api POST /items -d hello)
[[ $created =~ ^\{\"id\":([0-9]+),.*\"body\":\"hello\"\}\ 201$ ]] || fail "POST /items: $created"
id=${BASH_REMATCH[1]}
[[ $(api GET /items) == *'"body":"hello"'*' 200' ]] || fail "GET /items lacks the new item"
[ "$(api DELETE /items/$id)" = '{"deleted":1} 200' ] || fail "DELETE /items/$id"
[ "$(api DELETE /items/$id)" = '{"error":"not found"} 404' ] || fail "second DELETE /items/$id"
ssl=$(docker exec pursc-pg-test psql -U postgres -tAc "SELECT bool_and(ssl) FROM pg_stat_ssl JOIN pg_stat_activity USING (pid) WHERE backend_type = 'client backend' AND client_addr IS NOT NULL")
[ "$ssl" = t ] || fail "pool connections are not encrypted: $ssl"
[ "$(api GET /items)" = '[] 200' ] || fail "GET /items after DELETE"
docker exec pursc-pg-test psql -U postgres -tAc "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()" > /dev/null
[ "$(api GET /items)" = '[] 200' ] || fail "GET /items after the server dropped the pool's connections"
done_ok "verify-full with channel binding: CRUD"

for c in "127.0.0.1:55432/postgres?sslmode=require 200" \
         "127.0.0.1:55432/postgres?sslmode=verify-full&sslrootcert=$certs/ca.crt 500" \
         "localhost:55432/postgres?sslmode=verify-ca 500" \
         "localhost:55432/postgres?sslmode=disable 500"; do
  serve 1 "$db${c% *}"
  status=$(api GET /items)
  [ "${status##* }" = "${c##* }" ] || fail "${c% *}: got $status"
  done_ok "${c% *} -> ${c##* }"
done
