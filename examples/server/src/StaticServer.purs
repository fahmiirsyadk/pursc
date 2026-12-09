-- | An API beside a single-page app's files: `Pursc.HTTP.Static.spaWith` in front of the routes, one of which
-- | serves the typed `GreetApi.greet` endpoint and one of which calls it as a client.
module StaticServer where

import Prelude

import Data.Array (replicate)
import Data.Foldable (fold)
import Effect (Effect)
import GreetApi (greet)
import Pursc.HTTP (serveReply, text)
import Pursc.HTTP.Api (call)
import Pursc.HTTP.Middleware (withAff)
import Pursc.HTTP.Routes (dispatch, get, handle, lit, notFound, (</>))
import Pursc.HTTP.Static (securityHeaders, spaWith)

main :: Effect Unit
main = serveReply 8080 (spaWith { headers: securityHeaders } "public" (dispatch routes notFound))
  where
  routes =
    [ get (lit "api" </> lit "hello") \_ r -> text r "hello from the API"
    , handle greet \name times -> pure (fold (replicate times name))
    , get (lit "api" </> lit "self") (withAff \_ -> call "http://127.0.0.1:8080" greet "Ada" 2 <#> \s -> { status: 200, headers: [], body: s })
    ]
