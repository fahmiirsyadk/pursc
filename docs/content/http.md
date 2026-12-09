A route is a value, and the path that matches a request also builds the link to it. Links therefore can not drift from the routes that answer them.

## Paths

A `Path` matches request paths and builds links from the same definition. Segments are matched percent-decoded, and `link` percent-encodes them on the way out.

```purescript
userPost :: forall r. Path (Int -> String -> r) r
userPost = lit "users" </> int "id" </> lit "posts" </> str "slug"

link userPost 1 "hi" -- "/users/1/posts/hi"
```

`queryParam` and `queryParams` read a request's query string.

## A server

```purescript
module Main where

import Prelude

import Data.Foldable (for_)
import Effect (Effect)
import Pursc.HTTP (acceptWebSocket, end, eventStream, noHandlers, sendEvent, sendText, serveReply, text)
import Pursc.HTTP.Routes (Handler, Path, Route, dispatch, get, int, lit, notFound, (</>))

userRoute :: forall r. Path (Int -> r) r
userRoute = lit "users" </> int "id"

events :: Handler
events _ r = do
  w <- eventStream r
  for_ [ "tick-1", "tick-2" ] \d -> sendEvent w { event: "tick", data: d }
  end w

echo :: Handler
echo _ r = acceptWebSocket r $ noHandlers
  { open = \ws -> void (sendText ws "connected")
  , message = \ws msg -> void (sendText ws msg)
  }

app :: Array (Route Handler)
app =
  [ get (lit "health") \_ r -> text r "ok"
  , get userRoute \id _ r -> text r ("user " <> show id)
  , get (lit "events") events
  , get (lit "ws") echo
  ]

main :: Effect Unit
main = serveReply 8080 (dispatch app notFound)
```

- **`get`** takes a path and a handler, and the captures of the path arrive before the request.
- **`dispatch`** tries each route in order and hands what is left to `notFound`.
- **Middleware** is a function from one handler to another, so it composes with `<<<`.
- **`serveReply`** starts the server and keeps it up.

## Parsing a URL

`Pursc.URL` parses with the same rules a browser uses, and hands back the parts rather than an opaque object:

```purescript
case parse "https://user:pw@example.com:8443/a?b=c#d" of
  Just u -> do
    log u.origin      -- "https://example.com:8443"
    log u.pathname    -- "/a"
    log u.search      -- "?b=c"
    log (portOf u)    -- Just 8443
  Nothing -> log "not a URL"
```

- **`parse` and `parseWith base`** take an absolute URL, or one relative to a base; `parseRelative base ref` resolves a link the way a page does.
- **`canParse`** answers the same question without the record, for a validation rule.
- **The record** has `href, protocol, username, password, host, hostname, port, pathname, search, hash, origin` — the fields a WHATWG `URL` reports, so `protocol` keeps its colon, a default port is empty, and `origin` is `"null"` for a scheme that has none.
- **`render`** gives back the normalized URL, which is the same string `href` holds.

## Streams and sockets

`eventStream` sends server-sent events, and `acceptWebSocket` upgrades a request to a WebSocket. Streamed bodies and WebSockets apply backpressure, so a slow reader slows the producer instead of filling memory.

## Workers

Requests are spread over worker processes, so keep state in a database such as `pursc-pg` or `pursc-sqlite`, not in memory. `PURSC_WORKERS` sets the number of workers.
