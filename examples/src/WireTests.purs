module WireTests where

import Prelude

import Data.Array (range)
import Data.Either (Either(..), either)
import Data.Array (length)
import Data.Foldable (sum, traverse_)
import Data.Maybe (Maybe(..))
import Data.Number (infinity, isNaN, nan)
import Effect (Effect)
import Effect.Console (log)
import Pursc.HTTP.Api (Codec)
import Pursc.HTTP.Wire (WireCodec, array, boolean, convert, field, int, maybe, number, object, string, wire)
import Pursc.HTTP.Workers (Channel, publish, subscribe)

data Shape = Circle Number | Rect { w :: Int, h :: Int } | Empty

instance Show Shape where
  show (Circle r) = "(Circle " <> show r <> ")"
  show (Rect r) = "(Rect " <> show r <> ")"
  show Empty = "Empty"

-- | A sum type through a record of the one case that applies.
shape :: WireCodec Shape
shape = convert to from (object ado
  tag <- field "tag" _.tag string
  r <- field "r" _.r (maybe number)
  wh <- field "wh" _.wh (maybe (array int))
  in { tag, r, wh })
  where
  to = case _ of
    Circle r -> { tag: "circle", r: Just r, wh: Nothing }
    Rect { w, h } -> { tag: "rect", r: Nothing, wh: Just [ w, h ] }
    Empty -> { tag: "empty", r: Nothing, wh: Nothing }
  from = case _ of
    { tag: "circle", r: Just r } -> Right (Circle r)
    { tag: "rect", wh: Just [ w, h ] } -> Right (Rect { w, h })
    { tag: "empty" } -> Right Empty
    { tag } -> Left ("unknown shape " <> tag)

type Friend = { name :: String, since :: Int }

type User = { name :: String, age :: Int, score :: Number, admin :: Boolean, tags :: Array String, email :: Maybe String, friends :: Array Friend, shapes :: Array Shape }

friend :: WireCodec Friend
friend = object ado
  name <- field "name" _.name string
  since <- field "since" _.since int
  in { name, since }

user :: WireCodec User
user = object ado
  name <- field "name" _.name string
  age <- field "age" _.age int
  score <- field "score" _.score number
  admin <- field "admin" _.admin boolean
  tags <- field "tags" _.tags (array string)
  email <- field "email" _.email (maybe string)
  friends <- field "friends" _.friends (array friend)
  shapes <- field "shapes" _.shapes (array shape)
  in { name, age, score, admin, tags, email, friends, shapes }

roundTrip :: forall a. Show a => String -> Codec a -> a -> Effect Unit
roundTrip what c a = log (what <> ": " <> either ("failed: " <> _) show (c.decode (c.encode a)))

decodes :: forall a. Show a => String -> Codec a -> String -> Effect Unit
decodes what c s = log (what <> " " <> show s <> ": " <> either ("error: " <> _) show (c.decode s))

-- | Numbers whose text differs between Node and the native runtime: what matters is that each reads back exactly.
numbers :: Effect Unit
numbers = traverse_ check [ 0.0, -0.0, 0.1, -1.5, 1.0e300, 5.0e-324, 123456789.125, 1.0e21, nan, infinity, -infinity ]
  where
  c = wire number
  check x = log case c.decode (c.encode x) of
    Right y | isNaN x -> "NaN: " <> show (isNaN y)
    Right y -> show x <> ": " <> show (y == x && 1.0 / y == 1.0 / x)
    Left e -> show x <> ": failed: " <> e

main :: Effect Unit
main = do
  roundTrip "int" (wire int) 42
  traverse_ (roundTrip "int" (wire int)) [ 0, -1, 2147483647, -2147483648 ]
  log ("int text: " <> (wire int).encode (-17))
  traverse_ (roundTrip "string" (wire string)) [ "", "a:b,c", "12:", "héllo ✓ 😀", "line\nbreak \"quoted\"" ]
  log ("string text: " <> (wire string).encode "😀:,")
  traverse_ (roundTrip "boolean" (wire boolean)) [ true, false ]
  roundTrip "array" (wire (array (array int))) [ [], [ 1 ], [ 2, 3, -4 ] ]
  roundTrip "maybe" (wire (array (maybe string))) [ Nothing, Just "", Just "x" ]
  numbers
  let
    ada =
      { name: "Ada", age: 36, score: 9.5, admin: true, tags: [ "math", "engines" ], email: Just "ada@example.com"
      , friends: [ { name: "Charles", since: 1833 }, { name: "Mary", since: 1834 } ]
      , shapes: [ Circle 1.5, Rect { w: 3, h: 4 }, Empty ]
      }
  roundTrip "user" (wire user) ada
  log ("user text: " <> (wire user).encode ada { score = -0.0, shapes = [ Empty, Circle 2.5e-8 ] })
  let big = wire (array int)
  log ("big array: " <> either identity (\xs -> show (length xs) <> " " <> show (sum xs)) (big.decode (big.encode (range 1 2000 <#> (_ * 7)))))
  decodes "int" (wire int) ""
  decodes "int" (wire int) "12"
  decodes "int" (wire int) "abc,"
  decodes "int" (wire int) "99999999999,"
  decodes "int" (wire int) "1,2,"
  decodes "number" (wire number) ","
  decodes "number" (wire number) "abc,"
  decodes "string" (wire string) "3:ab"
  decodes "string" (wire string) "x:ab"
  decodes "boolean" (wire boolean) "x"
  decodes "array" (wire (array int)) "2,1,"
  decodes "array" (wire (array int)) "2,1,x,"
  decodes "maybe" (wire (maybe int)) "?"
  decodes "friend" (wire friend) "3:Bob"
  decodes "friend" (wire friend) "3:Bob1.5,"
  decodes "shape" (wire shape) "6:square--"
  workers

chat :: Channel User
chat = { name: "chat", codec: wire user }

-- | The codec carries a `Pursc.HTTP.Workers` message: a publish reaches this worker's subscriber at once, since this
-- | program does not serve. `scripts/workers-test.sh` sends calls between workers.
workers :: Effect Unit
workers = do
  unsubscribe <- subscribe chat \u -> log ("got " <> u.name <> " with " <> show u.friends)
  publish chat { name: "Grace", age: 85, score: 1.0e-7, admin: false, tags: [], email: Nothing, friends: [ { name: "Ada", since: 1 } ], shapes: [] }
  unsubscribe
