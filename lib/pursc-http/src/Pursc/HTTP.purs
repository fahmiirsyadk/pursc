-- | An HTTP/1.1 and HTTP/2 server and an HTTP/1.1 client for native programs.
-- |
-- | A server runs on `127.0.0.1` (or `PURSC_HOST`) and, on Linux, as `PURSC_WORKERS` forked processes, one per
-- | core by default. `serve` and `serveAff` cover handlers that compute a whole response. `serveReply` gives the
-- | handler the request's `Reply` instead, which can also stream the body (server-sent events, long downloads) or
-- | accept a WebSocket. `serveBody` also hands over the request body unread, for uploads read chunk by chunk.
module Pursc.HTTP
  ( module Pursc.HTTP.Client
  , Request
  , Reply
  , BodyWriter
  , WebSocket
  , WebSocketHandlers
  , serve
  , serveAsync
  , serveAff
  , serveReply
  , BodyReader
  , serveBody
  , readChunk
  , readChunkFx
  , reply
  , text
  , stream
  , write
  , end
  , onDrain
  , eventStream
  , sendEvent
  , acceptWebSocket
  , noHandlers
  , sendText
  , closeWebSocket
  , onSocketDrain
  , runAffFx
  ) where

import Prelude

import Data.Array (intercalate)
import Data.Either (Either(..), either)
import Data.Maybe (Maybe)
import Data.Nullable (Nullable, toMaybe)
import Data.String (Pattern(..), split)
import Effect (Effect)
import Effect.Aff (Aff, makeAff, nonCanceler)
import Effect.Exception (Error, error)
import Node.Buffer.Immutable (ImmutableBuffer)
import Pursc.HTTP.Client (FetchRequest, Header, Response, fetch, fetchText, percentDecode, percentEncode)

-- | `path` excludes the query string, which is in `query` without its `?`. The body is read whole, up to
-- | `PURSC_MAX_BODY` bytes (10 MiB by default); a larger one is answered with 413 before the handler runs.
type Request = { method :: String, path :: String, query :: String, headers :: Array Header, body :: String }

-- | Serves `port`, answering each request with the response the handler's effect returns. A handler that throws
-- | gets a 500, and the server keeps serving.
foreign import serve :: Int -> (Request -> Effect Response) -> Effect Unit

-- | The answering side of one request. The first answer counts and later ones are ignored, and a request that is
-- | never answered keeps its connection waiting.
foreign import data Reply :: Type

-- | Serves `port`, handing each request and its `Reply` to the handler, which can answer after it returns.
foreign import serveReply :: Int -> (Request -> Reply -> Effect Unit) -> Effect Unit

-- | A request body that `serveBody` leaves unread.
foreign import data BodyReader :: Type

-- | Serves `port` like `serveReply`, but calls the handler as soon as a request's headers arrive, with the body
-- | still unread: `body` is empty, and the handler reads it with `readChunk`. `PURSC_MAX_BODY` does not apply, so
-- | the handler decides how much to take. Read the body before answering: once its request is answered, a body's
-- | unread rest is gone.
foreign import serveBody :: Int -> (Request -> BodyReader -> Reply -> Effect Unit) -> Effect Unit

foreign import readChunkFx :: BodyReader -> (String -> Effect Unit) -> (Nullable ImmutableBuffer -> Effect Unit) -> Effect Unit

-- | The next chunk of the body as it arrived, or `Nothing` once the body has ended. The connection is read only as
-- | chunks are asked for, so a handler that reads slowly slows the client down instead of buffering its upload.
-- | It fails when the client drops mid-body, a read of the same body is pending, or the request has been answered.
readChunk :: BodyReader -> Aff (Maybe ImmutableBuffer)
readChunk r = makeAff \k -> readChunkFx r (k <<< Left <<< error) (k <<< Right <<< toMaybe) $> nonCanceler

-- | Answers with a whole response.
foreign import reply :: Reply -> Response -> Effect Unit

-- | Answers 200 with a `text/plain` body.
text :: Reply -> String -> Effect Unit
text r body = reply r { status: 200, headers: [ { name: "Content-Type", value: "text/plain" } ], body }

-- | Serves `port` with a handler that answers through the callback it is given, now or later.
serveAsync :: Int -> (Request -> (Response -> Effect Unit) -> Effect Unit) -> Effect Unit
serveAsync port handler = serveReply port \req r -> handler req (reply r)

foreign import runAffFx :: forall a. (Either Error a -> Effect Unit) -> Aff a -> Effect Unit

-- | Serves `port` with an `Aff` handler. A handler that fails gets a 500.
serveAff :: Int -> (Request -> Aff Response) -> Effect Unit
serveAff port handler = serveAsync port \req respond ->
  runAffFx (either (const (respond { status: 500, headers: [], body: "Internal Server Error" })) respond) (handler req)

-- | The body of a streamed response, sent chunk by chunk with chunked transfer encoding.
foreign import data BodyWriter :: Type

-- | Answers with a status and headers, and returns the writer for the body that follows.
foreign import stream :: Reply -> Int -> Array Header -> Effect BodyWriter

-- | Queues one chunk of the body. It is false when the client has gone or the body has ended, so a producer
-- | knows when to stop. Chunks wait in a send buffer of `PURSC_SEND_BUFFER` bytes (4 MiB by default) until the
-- | client takes them; a write that would overflow it drops the connection and is false, so a client that stops
-- | reading costs bounded memory. A producer of more than that paces itself with `onDrain`.
foreign import write :: BodyWriter -> String -> Effect Boolean

-- | Runs the effect once every chunk written so far has gone to the client's connection, on a later turn of the
-- | event loop. It never runs if the connection is gone first. Writing a chunk and continuing in `onDrain` sends a
-- | body of any size at the client's pace:
-- |
-- | ```purescript
-- | send w n = when (n > 0) do
-- |   _ <- write w chunk
-- |   onDrain w (send w (n - 1))
-- | ```
foreign import onDrain :: BodyWriter -> Effect Unit -> Effect Unit

-- | Ends the body, which completes the response.
foreign import end :: BodyWriter -> Effect Unit

-- | Answers with a `text/event-stream` for server-sent events.
eventStream :: Reply -> Effect BodyWriter
eventStream r = stream r 200
  [ { name: "Content-Type", value: "text/event-stream" }
  , { name: "Cache-Control", value: "no-cache" }
  ]

-- | Sends one server-sent event. An empty `event` sends an unnamed one, which browsers deliver as `message`.
sendEvent :: BodyWriter -> { event :: String, data :: String } -> Effect Boolean
sendEvent w e = write w (named <> intercalate "\n" (map ("data: " <> _) (split (Pattern "\n") e.data)) <> "\n\n")
  where
  named = if e.event == "" then "" else "event: " <> e.event <> "\n"

-- | An open WebSocket connection.
foreign import data WebSocket :: Type

-- | What a WebSocket does as it runs. `open` runs once the handshake is done, `message` for each message (binary
-- | messages are decoded as UTF-8), and `close` once, after either side closes it. A message over `PURSC_MAX_BODY`
-- | bytes closes the socket.
type WebSocketHandlers =
  { open :: WebSocket -> Effect Unit
  , message :: WebSocket -> String -> Effect Unit
  , close :: Effect Unit
  }

foreign import acceptWebSocketFx :: Reply -> (WebSocket -> Effect Unit) -> (WebSocket -> String -> Effect Unit) -> Effect Unit -> Effect Unit

-- | Accepts a WebSocket upgrade request and runs the socket with `handlers`. A request that is not an upgrade gets
-- | a 400.
-- | Handlers that do nothing, to override only the ones a socket needs: `noHandlers { open = ... }`.
noHandlers :: WebSocketHandlers
noHandlers = { open: \_ -> pure unit, message: \_ _ -> pure unit, close: pure unit }

acceptWebSocket :: Reply -> WebSocketHandlers -> Effect Unit
acceptWebSocket r h = acceptWebSocketFx r h.open h.message h.close

-- | Queues a text message. It is false once the socket is closed. Like `write`, messages wait in a send buffer of
-- | `PURSC_SEND_BUFFER` bytes, and one that would overflow it drops the connection and is false.
foreign import sendText :: WebSocket -> String -> Effect Boolean

-- | Closes the socket; its `close` handler runs when the closing handshake is done.
foreign import closeWebSocket :: WebSocket -> Effect Unit

-- | Like `onDrain` for a socket: runs the effect once every message sent so far has gone to the connection, on a
-- | later turn of the event loop, and never if the socket closes first.
foreign import onSocketDrain :: WebSocket -> Effect Unit -> Effect Unit
