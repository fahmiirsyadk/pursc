-- | An endpoint shared by StaticServer, which serves it, and any client, which calls it.
module GreetApi where

import Prelude

import Data.Argonaut.Core (fromNumber, fromString, stringify, toNumber, toString)
import Data.Argonaut.Parser (jsonParser)
import Data.Either (hush, note)
import Data.Int as Int
import Effect.Aff (Aff)
import Pursc.HTTP.Api (Endpoint)
import Pursc.HTTP.Path (lit, str, (</>))

greet :: Endpoint (String -> Int -> Aff String) Int String
greet =
  { method: "POST"
  , path: lit "api" </> lit "greet" </> str "name"
  , request: { encode: stringify <<< fromNumber <<< Int.toNumber, decode: note "expected an integer" <<< (Int.fromNumber <=< toNumber <=< hush <<< jsonParser) }
  , response: { encode: stringify <<< fromString, decode: note "expected a string" <<< (toString <=< hush <<< jsonParser) }
  }
