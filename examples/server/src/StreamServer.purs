module StreamServer where

import Prelude

import Data.Foldable (for_)
import Data.Monoid (power)
import Effect (Effect)
import Pursc.HTTP (acceptWebSocket, closeWebSocket, end, eventStream, noHandlers, onDrain, onSocketDrain, sendEvent, sendText, serveReply, stream, text, write)
import Pursc.HTTP.Routes (Handler, Route, dispatch, get, int, lit, (</>))

app :: Array (Route Handler)
app =
  [ get (lit "users" </> int "id") user
  , get (lit "events") events
  , get (lit "chunks") chunks
  , get (lit "download") download
  , get (lit "flood") flood
  , get (lit "ws") echo
  , get (lit "ws-download") wsDownload
  , get (lit "ws-flood") wsFlood
  ]

main :: Effect Unit
main = serveReply 8080 (dispatch app hello)

hello :: Handler
hello _ r = text r "Hello, World!"

user :: Int -> Handler
user id _ r = text r ("user " <> show id)

events :: Handler
events _ r = do
  w <- eventStream r
  for_ [ "one", "two", "three" ] \n -> sendEvent w { event: "tick", data: n }
  void (sendEvent w { event: "", data: "multi\nline" })
  end w

chunks :: Handler
chunks _ r = do
  w <- stream r 200 [ { name: "Content-Type", value: "text/plain" } ]
  for_ [ "a", "b", "c" ] (write w)
  end w

download :: Handler
download _ r = do
  w <- stream r 200 []
  let
    send 0 = end w
    send n = write w chunk *> onDrain w (send (n - 1))
  send 256

flood :: Handler
flood _ r = do
  w <- stream r 200 []
  let
    send 0 = end w
    send n = write w chunk >>= flip when (send (n - 1))
  send 1024

echo :: Handler
echo _ r = acceptWebSocket r noHandlers
  { open = \ws -> void (sendText ws "hello")
  , message = \ws msg -> if msg == "bye" then closeWebSocket ws else void (sendText ws ("echo: " <> msg))
  }

wsDownload :: Handler
wsDownload _ r = acceptWebSocket r noHandlers { open = \ws -> send ws 256 }
  where
  send ws 0 = closeWebSocket ws
  send ws n = sendText ws chunk *> onSocketDrain ws (send ws (n - 1))

wsFlood :: Handler
wsFlood _ r = acceptWebSocket r noHandlers { open = \ws -> send ws 1024 }
  where
  send _ 0 = pure unit
  send ws n = sendText ws chunk >>= flip when (send ws (n - 1))

chunk :: String
chunk = power "0123456789abcdef" 4096
