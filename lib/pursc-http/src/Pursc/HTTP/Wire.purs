-- | Compact codecs for messages between the workers of a server (`Pursc.HTTP.Workers`), built like the JSON codecs
-- | of `Pursc.HTTP.Json` but several times cheaper: a value is written as its fields in order, each scalar as text
-- | ended by a marker and each string with its length in front, so nothing is escaped, no field names are sent and
-- | no JSON tree or object is built on either side.
-- |
-- | ```purescript
-- | type Msg = { user :: String, room :: Int, tags :: Array String }
-- |
-- | msg :: WireCodec Msg
-- | msg = object ado
-- |   user <- field "user" _.user string
-- |   room <- field "room" _.room int
-- |   tags <- field "tags" _.tags (array string)
-- |   in { user, room, tags }
-- |
-- | chat :: Channel Msg
-- | chat = { name: "chat", codec: wire msg }
-- | ```
-- |
-- | The text is only meant for the same codec on the other end: it carries no field names or types, so a codec that
-- | changes shape cannot read what the old one wrote. Every worker of a server runs the same program, which is what
-- | makes that safe. Use `Pursc.HTTP.Json` for anything that leaves the server.
module Pursc.HTTP.Wire
  ( WireCodec
  , Fields
  , wire
  , int
  , number
  , string
  , boolean
  , array
  , maybe
  , object
  , field
  , convert
  ) where

import Prelude

import Control.Monad.ST as ST
import Control.Monad.ST.Ref as STRef
import Data.Array as Array
import Data.Array.ST as STA
import Data.Either (Either(..))
import Data.Foldable (foldl)
import Data.Maybe (Maybe(..))
import Data.String.CodeUnits as S
import Pursc.HTTP.Api (Codec)

-- | Writes an `a` after the text so far, and reads one back at an offset.
newtype WireCodec a = WireCodec { put :: a -> String -> String, get :: String -> Int -> Got a }

-- | A value and the offset after it, or why the text did not fit.
data Got a = Got a Int | Bad String

-- | The text of a value, as an `Api` codec for a `Channel` or `Service`.
wire :: forall a. WireCodec a -> Codec a
wire (WireCodec c) =
  { encode: \a -> c.put a ""
  , decode: \s -> case c.get s 0 of
      Got a i | i == S.length s -> Right a
      Got _ _ -> Left "unexpected text after the value"
      Bad e -> Left e
  }

foreign import putInt :: Int -> String -> String

foreign import putNumber :: Number -> String -> String

foreign import putString :: String -> String -> String

foreign import getIntImpl :: (Int -> Int -> Got Int) -> (String -> Got Int) -> String -> Int -> Got Int

foreign import getNumberImpl :: (Number -> Int -> Got Number) -> (String -> Got Number) -> String -> Int -> Got Number

foreign import getStringImpl :: (String -> Int -> Got String) -> (String -> Got String) -> String -> Int -> Got String

int :: WireCodec Int
int = WireCodec { put: putInt, get: getIntImpl Got Bad }

-- | Every `Number` reads back exactly, including `NaN`, the infinities and `-0`.
number :: WireCodec Number
number = WireCodec { put: putNumber, get: getNumberImpl Got Bad }

string :: WireCodec String
string = WireCodec { put: putString, get: getStringImpl Got Bad }

boolean :: WireCodec Boolean
boolean = WireCodec
  { put: \b acc -> acc <> if b then "t" else "f"
  , get: \s i -> case S.charAt i s of
      Just 't' -> Got true (i + 1)
      Just 'f' -> Got false (i + 1)
      _ -> Bad "expected a boolean"
  }

array :: forall a. WireCodec a -> WireCodec (Array a)
array (WireCodec c) = WireCodec
  { put: \xs acc -> foldl (\out x -> c.put x out) (putInt (Array.length xs) acc) xs
  , get: \s i0 -> case getIntImpl Got Bad s i0 of
      Bad _ -> Bad "expected an array"
      Got n i1 -> ST.run do
        out <- STA.new
        at <- STRef.new i1
        err <- STRef.new Nothing
        k <- STRef.new 0
        ST.while ((\k' e -> k' < n && e == Nothing) <$> STRef.read k <*> STRef.read err) do
          i <- STRef.read at
          k' <- STRef.read k
          case c.get s i of
            Got x j -> void (STA.push x out *> STRef.write j at *> STRef.write (k' + 1) k)
            Bad e -> void (STRef.write (Just (show k' <> ": " <> e)) err)
        STRef.read err >>= case _ of
          Just e -> pure (Bad e)
          Nothing -> Got <$> STA.unsafeFreeze out <*> STRef.read at
  }

maybe :: forall a. WireCodec a -> WireCodec (Maybe a)
maybe (WireCodec c) = WireCodec
  { put: \m acc -> case m of
      Nothing -> acc <> "-"
      Just x -> c.put x (acc <> "+")
  , get: \s i -> case S.charAt i s of
      Just '-' -> Got Nothing (i + 1)
      Just '+' -> case c.get s (i + 1) of
        Got x j -> Got (Just x) j
        Bad e -> Bad e
      _ -> Bad "expected a Maybe"
  }

-- | The fields of an `r`, each written from `r` and read into an `a`, in order; combine them with `ado` or `<*>`.
newtype Fields r a = Fields { put :: r -> String -> String, get :: String -> Int -> Got a }

instance Functor (Fields r) where
  map f (Fields p) = Fields p
    { get = \s i -> case p.get s i of
        Got a j -> Got (f a) j
        Bad e -> Bad e
    }

instance Apply (Fields r) where
  apply (Fields f) (Fields a) = Fields
    { put: \r acc -> a.put r (f.put r acc)
    , get: \s i -> case f.get s i of
        Bad e -> Bad e
        Got g j -> case a.get s j of
          Got x k -> Got (g x) k
          Bad e -> Bad e
    }

instance Applicative (Fields r) where
  pure a = Fields { put: \_ acc -> acc, get: \_ i -> Got a i }

-- | The field `name`, read from an `r` with `get`. The name only labels errors: it is not written.
field :: forall r a. String -> (r -> a) -> WireCodec a -> Fields r a
field name get (WireCodec c) = Fields
  { put: \r acc -> c.put (get r) acc
  , get: \s i -> case c.get s i of
      Got a j -> Got a j
      Bad e -> Bad (name <> ": " <> e)
  }

object :: forall r. Fields r r -> WireCodec r
object (Fields p) = WireCodec p

-- | A codec for `b` through one for `a`: `to` turns a `b` into the `a` that is written, and `from` turns what is read
-- | back into a `b`, or fails. For a sum type, convert to and from a record or a tagged string.
convert :: forall a b. (b -> a) -> (a -> Either String b) -> WireCodec a -> WireCodec b
convert to from (WireCodec c) = WireCodec
  { put: \b acc -> c.put (to b) acc
  , get: \s i -> case c.get s i of
      Got a j -> case from a of
        Right b -> Got b j
        Left e -> Bad e
      Bad e -> Bad e
  }
