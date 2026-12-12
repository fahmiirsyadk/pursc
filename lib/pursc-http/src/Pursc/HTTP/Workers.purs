-- | Messages between the workers of a server. With `PURSC_WORKERS` > 1, each worker is its own process with its own
-- | heap, so a value in one worker's memory is invisible to the others. Workers share state by sending messages
-- | instead: a message is encoded with a `Codec`, and each receiver decodes its own copy. `Pursc.HTTP.Wire`'s codecs
-- | cost about half as much as `Pursc.HTTP.Json`'s for these messages.
-- |
-- | ```purescript
-- | chat :: Channel String
-- | chat = { name: "chat", codec: json string }
-- |
-- | counter :: Service Unit Int
-- | counter = { name: "counter", request: noBody, response: json int }
-- |
-- | main = do
-- |   provide counter 0 \n _ -> Tuple (n + 1) (n + 1)
-- |   leader (log "runs once, in one worker")
-- |   serveReply 8080 \req r -> ...
-- |     -- in a handler: publish chat "hi"; unsubscribe <- subscribe chat \msg -> ...; n <- call counter unit
-- | ```
-- |
-- | Register services and `leader` effects before `serve`, so every worker starts with them. Worker 0 runs the
-- | services and the `leader` effects; the other workers reach the services through the parent process. With one
-- | worker, or in a program that does not serve, everything runs in the one process. Subscriptions and services end
-- | when the server stops, and a call to a stopped worker 0 fails.
module Pursc.HTTP.Workers
  ( Channel
  , Service
  , publish
  , subscribe
  , provide
  , call
  , leader
  ) where

import Prelude

import Data.Either (Either(..), either)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Aff (Aff, makeAff, nonCanceler, throwError)
import Effect.Exception (error, throw)
import Effect.Ref as Ref
import Pursc.HTTP.Api (Codec)

-- | A named stream of `a` messages.
type Channel a = { name :: String, codec :: Codec a }

-- | A named service taking `q` requests and answering `r`.
type Service q r = { name :: String, request :: Codec q, response :: Codec r }

foreign import publishFx :: String -> String -> Effect Unit

foreign import subscribeFx :: String -> (String -> Effect Unit) -> Effect (Effect Unit)

foreign import provideFx :: String -> (String -> Effect String) -> Effect Unit

foreign import callFx :: String -> String -> (String -> Effect Unit) -> (String -> Effect Unit) -> Effect Unit

-- | Sends a message to the channel's subscribers in every worker, this worker's at once.
publish :: forall a. Channel a -> a -> Effect Unit
publish ch a = publishFx ch.name (ch.codec.encode a)

-- | Runs the callback on each message of the channel in this worker, until the returned effect unsubscribes it.
subscribe :: forall a. Channel a -> (a -> Effect Unit) -> Effect (Effect Unit)
subscribe ch k = subscribeFx ch.name (either (const (pure unit)) k <<< ch.codec.decode)

-- | Runs the service as a fold over its requests: the step takes the state and a request to the next state and the
-- | answer. Worker 0 holds the only state, and answers the calls of every worker one at a time.
provide :: forall s q r. Service q r -> s -> (s -> q -> Tuple s r) -> Effect Unit
provide svc s0 step = do
  state <- Ref.new s0
  provideFx svc.name \req -> case svc.request.decode req of
    Left e -> throw e
    Right q -> do
      Tuple s r <- flip step q <$> Ref.read state
      Ref.write s state
      pure (svc.response.encode r)

-- | Asks the service for an answer. It fails when no service has the name, its step throws, or the server stopped.
call :: forall q r. Service q r -> q -> Aff r
call svc q = do
  res <- makeAff \k -> callFx svc.name (svc.request.encode q) (k <<< Left <<< error) (k <<< Right) $> nonCanceler
  either (throwError <<< error) pure (svc.response.decode res)

-- | Runs the effect once per server, in worker 0 when it starts: work that must not run in every worker, such as a
-- | timer that cleans up a database. Registered after `serve`, it runs at once in worker 0 and nowhere else.
foreign import leader :: Effect Unit -> Effect Unit
