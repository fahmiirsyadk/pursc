-- | JSON codecs that compose, for `Pursc.HTTP.Api` endpoints and anything else, on native programs, Node.js and
-- | browsers. A `JsonCodec a` encodes an `a` to `Json` and decodes it back, failing with the path to the value
-- | that did not fit. Records and other types are built field by field:
-- |
-- | ```purescript
-- | type User = { name :: String, age :: Int, tags :: Array String, email :: Maybe String }
-- |
-- | user :: JsonCodec User
-- | user = object ado
-- |   name <- field "name" _.name string
-- |   age <- field "age" _.age int
-- |   tags <- field "tags" _.tags (array string)
-- |   email <- field "email" _.email (maybe string)
-- |   in { name, age, tags, email }
-- |
-- | json user :: Codec User -- for an Endpoint's request or response
-- | ```
module Pursc.HTTP.Json
  ( JsonCodec
  , Props
  , json
  , int
  , number
  , string
  , boolean
  , array
  , maybe
  , object
  , field
  ) where

import Prelude

import Data.Argonaut.Core (Json, fromArray, fromBoolean, fromNumber, fromObject, fromString, isNull, jsonNull, stringify, toArray, toBoolean, toNumber, toObject, toString)
import Data.Argonaut.Parser (jsonParser)
import Data.Bifunctor (lmap)
import Data.Either (Either(..), note)
import Data.FunctorWithIndex (mapWithIndex)
import Data.Int as Int
import Data.Maybe (Maybe(..), fromMaybe)
import Data.Maybe as Maybe
import Data.Traversable (sequence)
import Data.Tuple (Tuple(..))
import Foreign.Object (Object)
import Foreign.Object as Object
import Pursc.HTTP.Api (Codec)

type JsonCodec a = { encode :: a -> Json, decode :: Json -> Either String a }

-- | The JSON text of a value, as an `Api` codec.
json :: forall a. JsonCodec a -> Codec a
json c = { encode: stringify <<< c.encode, decode: c.decode <=< jsonParser }

scalar :: forall a. String -> (a -> Json) -> (Json -> Maybe a) -> JsonCodec a
scalar what encode get = { encode, decode: note ("expected " <> what) <<< get }

number :: JsonCodec Number
number = scalar "a number" fromNumber toNumber

int :: JsonCodec Int
int = scalar "an integer" (fromNumber <<< Int.toNumber) (Int.fromNumber <=< toNumber)

string :: JsonCodec String
string = scalar "a string" fromString toString

boolean :: JsonCodec Boolean
boolean = scalar "a boolean" fromBoolean toBoolean

array :: forall a. JsonCodec a -> JsonCodec (Array a)
array c =
  { encode: fromArray <<< map c.encode
  , decode: sequence <<< mapWithIndex (\i -> at (show i) <<< c.decode) <=< note "expected an array" <<< toArray
  }

-- | `null`, or a missing field, for `Nothing`.
maybe :: forall a. JsonCodec a -> JsonCodec (Maybe a)
maybe c = { encode: Maybe.maybe jsonNull c.encode, decode: \j -> if isNull j then Right Nothing else Just <$> c.decode j }

-- | The fields of an `r`, each encoded from `r` and decoded into an `a`; combine them with `ado` or `<*>`.
newtype Props r a = Props { encode :: r -> Array (Tuple String Json), decode :: Object Json -> Either String a }

instance Functor (Props r) where
  map f (Props p) = Props p { decode = map f <<< p.decode }

instance Apply (Props r) where
  apply (Props f) (Props a) = Props { encode: f.encode <> a.encode, decode: \o -> f.decode o <*> a.decode o }

instance Applicative (Props r) where
  pure a = Props { encode: const [], decode: const (Right a) }

-- | The field `name`, read from an `r` with `get`.
field :: forall r a. String -> (r -> a) -> JsonCodec a -> Props r a
field name get c = Props
  { encode: \r -> [ Tuple name (c.encode (get r)) ]
  , decode: at name <<< c.decode <<< fromMaybe jsonNull <<< Object.lookup name
  }

object :: forall r. Props r r -> JsonCodec r
object (Props p) = { encode: fromObject <<< Object.fromFoldable <<< p.encode, decode: p.decode <=< note "expected an object" <<< toObject }

at :: forall a. String -> Either String a -> Either String a
at key = lmap \e -> key <> ": " <> e
