# HTTP server

## Paths

A `Path` matches request paths and builds links from the same definition. Segments are matched percent-decoded, and `link` percent-encodes them.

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

## Streams and sockets

`eventStream` sends server-sent events, and `acceptWebSocket` upgrades a request to a WebSocket. Streamed bodies and WebSockets apply backpressure.

## Workers

Requests are spread over worker processes, so keep state in a database such as `pursc-pg` or `pursc-sqlite`, not in memory. `PURSC_WORKERS` sets the number of workers.
