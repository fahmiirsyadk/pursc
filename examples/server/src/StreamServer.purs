module StreamServer where

import Prelude

import Data.Foldable (for_)
import Data.Monoid (power)
import Effect (Effect)
import Pursc.HTTP (BodyWriter, Reply, Request, WebSocket, acceptWebSocket, closeWebSocket, end, eventStream, onDrain, onSocketDrain, reply, sendEvent, sendText, serveReply, stream, write)

-- | `/events` sends three server-sent events, `/chunks` streams a plain body in pieces, and `/ws` echoes each
-- | WebSocket message back with a prefix, closing on "bye". `/download` and `/ws-download` send 256 chunks of
-- | 64 KiB at the client's pace, while `/flood` and `/ws-flood` write as many as 1024 without waiting, which overflows the send
-- | buffer of a client that doesn't keep up.
handle :: Request -> Reply -> Effect Unit
handle req r = case req.path of
  "/events" -> do
    w <- eventStream r
    for_ [ "one", "two", "three" ] \n -> sendEvent w { event: "tick", data: n }
    _ <- sendEvent w { event: "", data: "multi\nline" }
    end w
  "/chunks" -> do
    w <- stream r 200 [ { name: "Content-Type", value: "text/plain" } ]
    for_ [ "a", "b", "c" ] (write w)
    end w
  "/download" -> do
    w <- stream r 200 []
    let
      send n = if n == 0 then end w else do
        _ <- write w chunk
        onDrain w (send (n - 1))
    send 256
  "/flood" -> do
    w <- stream r 200 []
    flood w 1024
  "/ws-download" -> acceptWebSocket r
    { open: \ws ->
        let
          send n = if n == 0 then closeWebSocket ws else do
            _ <- sendText ws chunk
            onSocketDrain ws (send (n - 1))
        in
          send 256
    , message: \_ _ -> pure unit
    , close: pure unit
    }
  "/ws-flood" -> acceptWebSocket r
    { open: \ws -> floodSocket ws 1024
    , message: \_ _ -> pure unit
    , close: pure unit
    }
  "/ws" -> acceptWebSocket r
    { open: \ws -> void (sendText ws "hello")
    , message: \ws text -> if text == "bye" then closeWebSocket ws else void (sendText ws ("echo: " <> text))
    , close: pure unit
    }
  _ -> reply r { status: 200, headers: [ { name: "Content-Type", value: "text/plain" } ], body: "Hello, World!" }

chunk :: String
chunk = power "0123456789abcdef" 4096

flood :: BodyWriter -> Int -> Effect Unit
flood w n = if n == 0 then end w else do
  ok <- write w chunk
  when ok (flood w (n - 1))

floodSocket :: WebSocket -> Int -> Effect Unit
floodSocket ws n = when (n > 0) do
  ok <- sendText ws chunk
  when ok (floodSocket ws (n - 1))

main :: Effect Unit
main = serveReply 8080 handle
