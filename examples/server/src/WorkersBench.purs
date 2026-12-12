-- | The cost of a message between workers, without the sockets: `WorkersBench MODE N` sends N messages in one
-- | process, where a call is answered in place and a publish reaches its one subscriber at once, so what remains is
-- | the codec, the Aff and the runtime's bookkeeping. MODE is call-int, call-record, publish-string or
-- | publish-record, each with a `-json` suffix for the JSON codecs or `-wire` for `Pursc.HTTP.Wire`, or `-text` for the identity codec on the encoded
-- | text, which is the floor no codec can beat.
module WorkersBench where

import Prelude

import Data.Array ((!!))
import Data.Either (Either(..))
import Data.Int as Int
import Data.Maybe (fromMaybe)
import Data.Tuple (Tuple(..))
import Effect (Effect, forE)
import Effect.Aff (Aff, launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Effect.Ref as Ref
import Node.Process (argv)
import Pursc.HTTP.Api (Codec)
import Pursc.HTTP.Json (JsonCodec, array, field, int, json, object, string)
import Pursc.HTTP.Wire as W
import Pursc.HTTP.Workers (Channel, Service, call, provide, publish, subscribe)

type Msg = { user :: String, room :: Int, text :: String, tags :: Array String }

msg :: JsonCodec Msg
msg = object ado
  user <- field "user" _.user string
  room <- field "room" _.room int
  text <- field "text" _.text string
  tags <- field "tags" _.tags (array string)
  in { user, room, text, tags }

wmsg :: W.WireCodec Msg
wmsg = W.object ado
  user <- W.field "user" _.user W.string
  room <- W.field "room" _.room W.int
  text <- W.field "text" _.text W.string
  tags <- W.field "tags" _.tags (W.array W.string)
  in { user, room, text, tags }

text :: Codec String
text = { encode: identity, decode: Right }

sample :: Msg
sample = { user: "ada", room: 7, text: "the meeting moved to 3pm, bring the slides", tags: [ "work", "urgent" ] }

main :: Effect Unit
main = do
  args <- argv
  let mode = fromMaybe "call-int-json" (args !! 2)
      n = fromMaybe 100000 (Int.fromString =<< args !! 3)
  sum <- Ref.new 0
  case mode of
    "call-int-json" -> calls n { name: "a", request: json int, response: json int } identity sum
    "call-int-text" -> calls n { name: "a", request: text, response: text } show sum
    "call-record-json" -> calls n { name: "a", request: json msg, response: json msg } (\i -> sample { room = i }) sum
    "call-record-text" -> calls n { name: "a", request: text, response: text } (\i -> stringify' (sample { room = i })) sum
    "publish-string-json" -> publishes n { name: "c", codec: json string } (\i -> "message " <> show i) sum
    "publish-string-text" -> publishes n { name: "c", codec: text } (\i -> "message " <> show i) sum
    "publish-record-json" -> publishes n { name: "c", codec: json msg } (\i -> sample { room = i }) sum
    "publish-record-text" -> publishes n { name: "c", codec: text } (\i -> stringify' (sample { room = i })) sum
    "call-int-wire" -> calls n { name: "a", request: W.wire W.int, response: W.wire W.int } identity sum
    "call-record-wire" -> calls n { name: "a", request: W.wire wmsg, response: W.wire wmsg } (\i -> sample { room = i }) sum
    "publish-string-wire" -> publishes n { name: "c", codec: W.wire W.string } (\i -> "message " <> show i) sum
    "publish-record-wire" -> publishes n { name: "c", codec: W.wire wmsg } (\i -> sample { room = i }) sum
    _ -> log ("unknown mode " <> mode)
  where
  stringify' = (json msg).encode

calls :: forall a. Int -> Service a a -> (Int -> a) -> Ref.Ref Int -> Effect Unit
calls n svc mk sum = do
  provide svc 0 \k q -> Tuple (k + 1) q
  launchAff_ (go 0)
  where
  go :: Int -> Aff Unit
  go i
    | i == n = liftEffect (Ref.read sum >>= \s -> log (show s))
    | otherwise = do
        _ <- call svc (mk i)
        liftEffect (Ref.modify_ (_ + 1) sum)
        go (i + 1)

publishes :: forall a. Int -> Channel a -> (Int -> a) -> Ref.Ref Int -> Effect Unit
publishes n ch mk sum = do
  _ <- subscribe ch \_ -> Ref.modify_ (_ + 1) sum
  forE 0 n \i -> publish ch (mk i)
  Ref.read sum >>= \s -> log (show s)
