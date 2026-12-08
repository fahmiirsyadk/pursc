-- | Serving `Pursc.HTTP.Path` routes and `Pursc.HTTP.Api` endpoints, which this module re-exports:
-- |
-- | ```purescript
-- | app :: Array (Route Handler)
-- | app = [ get userPost \id slug req reply -> ..., handle greet \name times -> ... ]
-- |
-- | main = serveReply 8080 (dispatch app notFound)
-- | ```
module Pursc.HTTP.Routes
  ( module Pursc.HTTP.Path
  , Handler
  , dispatch
  , notFound
  , handle
  ) where

import Prelude hiding (compose)

import Data.Either (Either(..), either)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Pursc.HTTP (Header, Reply, Request, reply, runAffFx)
import Pursc.HTTP.Api (Endpoint)
import Pursc.HTTP.Path (Path, Route, compose, delete, describe, describePath, get, int, link, linkWith, lit, match, mount, post, put, queryParam, queryParams, root, route, segment, str, (</>))

type Handler = Request -> Reply -> Effect Unit

-- | A handler that answers with the first matching route, else with `fallback`.
dispatch :: Array (Route Handler) -> Handler -> Handler
dispatch routes fallback req = case match routes req.method req.path of
  Just h -> h req
  Nothing -> fallback req

notFound :: Handler
notFound _ r = reply r { status: 404, headers: [ plain ], body: "Not Found" }

-- | Serves an endpoint with a handler of its path's captures and its decoded request body, answering with the
-- | encoded result. A body that does not decode gets 400 with the reason, and a failed handler 500.
handle :: forall f req res. Endpoint f req res -> f -> Route Handler
handle e h = route e.method e.path h <#> \k req r -> case e.request.decode req.body of
  Left err -> reply r { status: 400, headers: [ plain ], body: err }
  Right body -> runAffFx (either (const (reply r { status: 500, headers: [ plain ], body: "Internal Server Error" })) (answer r)) (k body)
  where
  answer r res = reply r { status: 200, headers: [ { name: "Content-Type", value: "application/json" } ], body: e.response.encode res }

plain :: Header
plain = { name: "Content-Type", value: "text/plain" }
