module WorkersServer where

import Prelude

import Data.Either (either)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Aff (Aff)
import Effect.Console (log)
import Effect.Exception (message)
import Effect.Ref as Ref
import Effect.Timer (setInterval)
import Node.Process (pid)
import Pursc.HTTP (Reply, end, eventStream, runAffFx, sendEvent, serveReply, text)
import Pursc.HTTP.Api (noBody)
import Pursc.HTTP.Json (int, json, string)
import Pursc.HTTP.Routes (Handler, Route, dispatch, get, lit, str, (</>))
import Pursc.HTTP.Routes as Routes
import Pursc.HTTP.Wire (wire)
import Pursc.HTTP.Wire as W
import Pursc.HTTP.Workers (Channel, Service, call, leader, provide, publish, subscribe)

chat :: Channel String
chat = { name: "chat", codec: json string }

counter :: Service Int Int
counter = { name: "counter", request: wire W.int, response: wire W.int }

missing :: Service Unit Int
missing = { name: "missing", request: noBody, response: json int }

main :: Effect Unit
main = do
  provide counter 0 \total n -> Tuple (total + n) (total + n)
  -- The leader's repeating timer keeps running until the server stops, and must not keep the process alive after.
  leader do
    log "leader"
    void (setInterval 20 (pure unit))
  serveReply 8080 (dispatch app \_ r -> text r "Hello, World!")

app :: Array (Route Handler)
app =
  [ get (lit "listen") listen
  , get (lit "say" </> str "msg") say
  , get (lit "add" </> Routes.int "n") \n _ r -> answer r (call counter n)
  , get (lit "missing") \_ r -> answer r (call missing unit)
  ]

answer :: forall a. Show a => Reply -> Aff a -> Effect Unit
answer r = runAffFx (either (text r <<< message) (text r <<< show))

listen :: Handler
listen _ r = do
  w <- eventStream r
  _ <- sendEvent w { event: "pid", data: show pid }
  stop <- Ref.new (pure unit)
  unsubscribe <- subscribe chat \msg -> do
    _ <- sendEvent w { event: "chat", data: msg }
    when (msg == "bye") do
      join (Ref.read stop)
      end w
  Ref.write unsubscribe stop

say :: String -> Handler
say msg _ r = publish chat msg *> text r "sent"
