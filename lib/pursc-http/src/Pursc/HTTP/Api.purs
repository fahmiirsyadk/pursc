-- | Typed endpoints, defined once in a module that the server and its clients share. A server answers one with
-- | `Pursc.HTTP.Routes.handle`; a client calls it with `call`, from a native program, Node.js or a browser.
-- |
-- | ```purescript
-- | greet :: Endpoint (String -> Int -> Aff String) Int String
-- | greet = { method: "POST", path: lit "api" </> lit "greet" </> str "name", request: json int, response: json string }
-- |
-- | -- server: handle greet \name times -> pure (power name times)
-- | -- browser: call "" greet "Ada" 2
-- | ```
-- |
-- | A `Codec` is any pair of functions: `Pursc.HTTP.Json.json` makes one from a JSON codec, and any other
-- | library fits too, such as argonaut-codecs:
-- | `{ encode: stringify <<< encodeJson, decode: lmap printJsonDecodeError <<< (decodeJson <=< parseJson) }`.
module Pursc.HTTP.Api
  ( Codec
  , Endpoint
  , noBody
  , call
  ) where

import Prelude

import Data.Either (Either(..), either)
import Effect.Aff (Aff, throwError)
import Effect.Exception (error)
import Pursc.HTTP.Client (fetch)
import Pursc.HTTP.Path (Path, linkWith)

type Codec a = { encode :: a -> String, decode :: String -> Either String a }

-- | A method and path whose handler, after the path's captures, takes a `req` and gives a `res`.
type Endpoint f req res = { method :: String, path :: Path f (req -> Aff res), request :: Codec req, response :: Codec res }

-- | No request body, for GET and DELETE endpoints.
noBody :: Codec Unit
noBody = { encode: const "", decode: const (Right unit) }

-- | Calls an endpoint on the server at `base` (`""` for the page's own server in a browser), failing on a
-- | non-2xx status or a response that does not decode.
call :: forall f req res. String -> Endpoint f req res -> f
call base e = linkWith send e.path
  where
  send url body = do
    res <- fetch { method: e.method, url: base <> url, headers: [ { name: "Content-Type", value: "application/json" } ], body: e.request.encode body }
    if res.status >= 200 && res.status < 300 then either (throwError <<< error) pure (e.response.decode res.body)
    else throwError (error (show res.status <> " " <> res.body))
