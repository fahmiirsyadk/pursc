# Packages

## Shipped packages

- `pursc-http`: typed HTTP routing, middleware, HTTPS/TLS and WebSockets.
- `pursc-io`: async file and TCP I/O.
- `pursc-pg`: async PostgreSQL, with TLS, a connection pool and a statement cache.
- `pursc-sqlite`: bundled SQLite.
- `pursc-crypto`: SHA-256, HMAC, AES-256-GCM, scrypt, CSPRNG and HS256 JWT.

The standard library covers async `Node.ChildProcess`, `Aff` and `ParAff`, JSON, regex, and the `Node.*` modules.

## SQLite

```purescript
module Main where

import Prelude

import Data.Array (mapMaybe)
import Data.Foldable (traverse_)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Console (log)
import Pursc.SQLite (Value, asInt, asText, exec, execBatch, query, toParam, withDB, withTransaction)

type Item = { id :: Int, name :: String }

decodeItem :: Array Value -> Maybe Item
decodeItem [ idV, nameV ] = { id: _, name: _ } <$> asInt idV <*> asText nameV
decodeItem _ = Nothing

main :: Effect Unit
main = withDB ":memory:" \db -> do
  execBatch db "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);"
  withTransaction db $ traverse_ (\name -> exec db "INSERT INTO items (name) VALUES (?)" [ toParam name ])
    [ "alpha", "beta" ]
  items <- mapMaybe decodeItem <$> query db "SELECT id, name FROM items ORDER BY id" []
  traverse_ (log <<< show) items
```

## Resolution

A project names a package set version, and every dependency comes from that set. `pursc.lock` records each package's name, version and sha256, with the purs and set versions. Tarballs are checked against the registry's hashes and cached in `~/.cache/pursc`, shared by all projects.

`pursc-http` and `pursc-io` ship inside the binary, so a dependency with one of those names uses the built-in copy.
