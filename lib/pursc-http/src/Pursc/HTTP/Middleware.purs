-- | Composable middleware for `Pursc.HTTP` and `Pursc.HTTP.Routes`.
module Pursc.HTTP.Middleware
  ( Middleware
  , ResponseMiddleware
  , CorsConfig
  , defaultCors
  , findHeader
  , bearerToken
  , withAff
  , requireBearer
  , corsPreflight
  , logRequests
  , withResponseHeaders
  , withCors
  , withAuth
  , withLogging
  ) where

import Prelude

import Data.Array as Array
import Data.Either (either)
import Data.Maybe (Maybe(..))
import Data.String (toLower)
import Data.String.CodeUnits as CU
import Effect (Effect)
import Effect.Aff (Aff)
import Effect.Class (liftEffect)
import Pursc.HTTP (Header, Request, Response, reply, runAffFx)
import Pursc.HTTP.Routes (Handler)

-- | Transforms a callback-based `Routes.Handler`.
type Middleware = Handler -> Handler

-- | Transforms an `Aff`-based request handler so pre/post response hooks compose with `(<<<)`.
type ResponseMiddleware = (Request -> Aff Response) -> (Request -> Aff Response)

type CorsConfig =
  { allowOrigin :: String
  , allowMethods :: String
  , allowHeaders :: String
  , maxAge :: Maybe Int
  }

defaultCors :: CorsConfig
defaultCors =
  { allowOrigin: "*"
  , allowMethods: "GET, POST, PUT, PATCH, DELETE, OPTIONS"
  , allowHeaders: "Content-Type, Authorization"
  , maxAge: Just 86400
  }

corsHeaders :: CorsConfig -> Array Header
corsHeaders cfg =
  [ { name: "Access-Control-Allow-Origin", value: cfg.allowOrigin }
  , { name: "Access-Control-Allow-Methods", value: cfg.allowMethods }
  , { name: "Access-Control-Allow-Headers", value: cfg.allowHeaders }
  ]
    <> case cfg.maxAge of
      Just secs -> [ { name: "Access-Control-Max-Age", value: show secs } ]
      Nothing -> []

unauthorized :: Response
unauthorized =
  { status: 401
  , headers: [ { name: "Content-Type", value: "text/plain" } ]
  , body: "Unauthorized"
  }

-- | Case-insensitive header lookup.
findHeader :: String -> Array Header -> Maybe String
findHeader target = map _.value <<< Array.find (\h -> toLower h.name == needle)
  where
  needle = toLower target

-- | Extracts the token from `Authorization: Bearer <token>` (case-insensitive header and scheme).
bearerToken :: Request -> Maybe String
bearerToken req = do
  raw <- findHeader "authorization" req.headers
  if toLower (CU.take 7 raw) == "bearer " then Just (CU.drop 7 raw) else Nothing

-- | Bridges an `Aff Response` handler into a `Routes.Handler`, replying 500 on unhandled `Aff` failure.
withAff :: (Request -> Aff Response) -> Handler
withAff handler req r =
  runAffFx (either (const (reply r { status: 500, headers: [], body: "Internal Server Error" })) (reply r)) (handler req)

-- | Rejects callback requests missing a valid bearer token with `401 Unauthorized`.
requireBearer :: (String -> Effect Boolean) -> Middleware
requireBearer verify next req r = case bearerToken req of
  Nothing -> reply r unauthorized
  Just tok -> do
    ok <- verify tok
    if ok then next req r else reply r unauthorized

-- | Answers `OPTIONS` preflight requests with `204 No Content` and the configured CORS headers.
corsPreflight :: CorsConfig -> Middleware
corsPreflight cfg next req r =
  if req.method == "OPTIONS" then reply r { status: 204, headers: corsHeaders cfg, body: "" } else next req r

-- | Logs `"<METHOD> <PATH>"` before running the wrapped handler.
logRequests :: (String -> Effect Unit) -> Middleware
logRequests logFn next req r = logFn (req.method <> " " <> req.path) *> next req r

-- | Appends static headers to every response produced by an `Aff` handler.
withResponseHeaders :: Array Header -> ResponseMiddleware
withResponseHeaders extra next req = map (\res -> res { headers = res.headers <> extra }) (next req)

-- | Handles `OPTIONS` preflight with `204` and attaches CORS headers to every response.
withCors :: CorsConfig -> ResponseMiddleware
withCors cfg next req
  | req.method == "OPTIONS" = pure { status: 204, headers: corsHeaders cfg, body: "" }
  | otherwise = withResponseHeaders (corsHeaders cfg) next req

-- | Guards an `Aff` handler with asynchronous bearer token verification.
withAuth :: (String -> Aff Boolean) -> ResponseMiddleware
withAuth verify next req = case bearerToken req of
  Nothing -> pure unauthorized
  Just tok -> do
    ok <- verify tok
    if ok then next req else pure unauthorized

-- | Logs `"<METHOD> <PATH> -> <STATUS>"` around an `Aff` handler.
withLogging :: (String -> Effect Unit) -> ResponseMiddleware
withLogging logFn next req = do
  res <- next req
  liftEffect (logFn (req.method <> " " <> req.path <> " -> " <> show res.status))
  pure res
