module StreamServer where

import Prelude

import Data.Foldable (for_)
import Effect (Effect)
import Pursc.HTTP (Reply, Request, acceptWebSocket, closeWebSocket, end, eventStream, reply, sendEvent, sendText, serveReply, stream, write)

-- | `/events` sends three server-sent events, `/chunks` streams a plain body in pieces, and `/ws` echoes each
-- | WebSocket message back upper-cased by prefix, closing on "bye".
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
  "/ws" -> acceptWebSocket r
    { open: \ws -> void (sendText ws "hello")
    , message: \ws text -> if text == "bye" then closeWebSocket ws else void (sendText ws ("echo: " <> text))
    , close: pure unit
    }
  _ -> reply r { status: 200, headers: [ { name: "Content-Type", value: "text/plain" } ], body: "Hello, World!" }

main :: Effect Unit
main = serveReply 8080 handle
