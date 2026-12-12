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

## A client

`Pursc.HTTP.Client` works in native programs, on Node and in the browser:

- **`fetch req`** sends `{ method, url, headers, body }` and gives `{ status, headers, body }`. An error status is still a response; only a network failure fails the `Aff`.
- **`fetchBytes req`** gives the body as an `ArrayBuffer`, for an image or an archive. `Node.Buffer.Immutable.fromArrayBuffer` turns it into a buffer.
- **`fetchText url`** is a GET that returns the body.
- **`timeout (Milliseconds 2000.0) (fetch req)`** fails with `timed out after 2000.0 ms`, and cancels the request. It works on any `Aff`. Natively, `PURSC_FETCH_TIMEOUT_MS` (30 s by default) still bounds every request, so raise it for a longer timeout.

Natively, `http://` requests reuse pooled keep-alive connections, and `https://` requests go through rustls.

## Uploads

`serve` and `serveReply` read a request's whole body, up to `PURSC_MAX_BODY`, before the handler runs. `serveBody` calls the handler as soon as the headers arrive and hands it the body unread, for an upload of any size:

```purescript
main = serveBody 8080 \req body r -> runAffFx (either (const (text r "failed")) (text r)) (count body 0)

count :: BodyReader -> Int -> Aff String
count body n = readChunk body >>= case _ of
  Just chunk -> count body (n + Buffer.size chunk)
  Nothing -> pure ("bytes " <> show n)
```

- **`readChunk`** gives the next chunk as an `ImmutableBuffer`, so binary data arrives exactly as sent, or `Nothing` once the body has ended.
- **Read at your own pace.** The connection is read only as chunks are asked for, so a handler that writes each chunk to disk slows the client down instead of holding the upload in memory: a 256 MiB upload counted this way peaks at 38 MB of RSS.
- **Read before you answer.** Once the request is answered, the rest of its body is gone, and `readChunk` fails.

### Forms

`Pursc.HTTP.Multipart` reads a `multipart/form-data` body from the same `BodyReader`, one part at a time:

```purescript
main = serveBody 8080 \req body r -> case boundary req of
  Nothing -> text r "expected a form"
  Just b -> do
    form <- multipart b body
    runAffFx (either (text r <<< message) (text r)) (save form)

save form = nextPart form >>= case _ of
  Nothing -> pure "saved"
  Just part -> do
    -- part.name, part.filename, part.contentType, part.headers
    chunk <- readPart form   -- the part's data, chunk by chunk, Nothing at its end
    ...
```

- **`nextPart`** returns the next part's headers, or `Nothing` after the last. Data you didn't read from the current part is skipped.
- **`readPart`** streams the current part's data. Only the few bytes that could be the start of a boundary are held back, so a file of any size passes through at the client's pace.
- **`partBody`** collects the rest of a part in one buffer, for a text field.
- **Errors fail the `Aff`.** A body that ends early, or a malformed boundary, fails with a `multipart:` message. A part's headers are capped at 16 KiB.
- **Parameters.** `name` and `filename` are read from `Content-Disposition` by splitting on `;`, so a filename that contains a `;` is cut there.

## HTTP/2

A native server speaks HTTP/1.1 and HTTP/2 on the same port, choosing per connection. Under TLS (`PURSC_TLS_CERT` and `PURSC_TLS_KEY`) it offers `h2` first, so a browser loads a page's files over one connection. Without TLS it still accepts a client that opens with HTTP/2 (`curl --http2-prior-knowledge`, or a proxy configured for h2c). Handlers don't change: a request looks the same either way. WebSockets stay on HTTP/1.1, and a streamed body that falls `PURSC_SEND_BUFFER` behind resets only its own stream. On Node, `Pursc.HTTP` runs on `node:http`, which is HTTP/1.1 only.

## Workers

Requests are spread over worker processes, so keep state in a database such as `pursc-pg` or `pursc-sqlite`, not in memory. `PURSC_WORKERS` sets the number of workers.

Each worker has its own memory, so `Pursc.HTTP.Workers` lets workers share by sending messages. A message is encoded with a `Codec`, and each worker decodes its own copy. `Pursc.HTTP.Wire` builds codecs for these messages the way `Pursc.HTTP.Json` builds JSON ones, with `int`, `number`, `string`, `boolean`, `array`, `maybe`, `object` and `field`, but writes only the values in order, with no field names, escapes or JSON tree, so a message costs about half as much CPU as its JSON (a quarter for an `Int`). Its text is only for the same codec in the same program, so keep `json` for anything that leaves the server.

```purescript
import Pursc.HTTP.Wire (wire)
import Pursc.HTTP.Wire as W

chat :: Channel String
chat = { name: "chat", codec: json string }

counter :: Service Int Int
counter = { name: "counter", request: wire W.int, response: wire W.int }

main = do
  provide counter 0 \total n -> Tuple (total + n) (total + n)
  leader (log "runs once, in one worker")
  serveReply 8080 app

-- in a handler
publish chat "hello"                                -- every worker's subscribers get it
unsubscribe <- subscribe chat \msg -> sendText ws msg
total <- call counter 1                             -- in an Aff
```

- **`publish` and `subscribe`** broadcast to the channel's subscribers in every worker, such as one chat message to the WebSocket clients of all workers. A worker's own subscribers get the message at once.
- **`provide` and `call`** run a service as a fold over its requests, `state -> request -> Tuple state answer`, in worker 0 only. A call from any worker is answered one at a time from that one state, so a counter or a rate limit is global. A call fails when no service has the name, its step throws, or worker 0 has stopped.
- **`leader`** runs an effect once per server, in worker 0, for work that must not run in every worker.
- **Register services and `leader` before `serve`,** so every worker starts with them. With one worker, or on Node without `PURSC_WORKERS`, all of it runs in the one process. Subscriptions and services end when the server stops.
- **One machine only.** Messages go through the server's parent process. Across several machines, use a database, such as PostgreSQL's `LISTEN`/`NOTIFY` through `pursc-pg`.
