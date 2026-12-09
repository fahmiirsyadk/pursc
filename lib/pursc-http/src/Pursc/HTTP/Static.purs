-- | Files for `serveReply` handlers, such as a web app's `dist/` beside its API:
-- |
-- | ```purescript
-- | main = serveReply 8080 (spa "dist" (dispatch api notFound))
-- | ```
-- |
-- | GET and HEAD requests naming a file under the directory get it, with its content type and an ETag that
-- | revalidates with 304; a directory gets its `index.html`. A text file is sent gzipped to a client that asks for
-- | it, with an ETag of its own. Other requests, and paths that would leave the directory, go to the next handler.
-- | A program built with `pursc build --embed dist` carries `dist/` and serves that copy, so it runs from anywhere.
module Pursc.HTTP.Static
  ( static
  , spa
  , staticWith
  , spaWith
  , securityHeaders
  ) where

import Prelude

import Data.Array (concatMap)
import Data.Maybe (fromMaybe, maybe)
import Data.String (Pattern(..), contains)
import Effect (Effect)
import Pursc.HTTP (Header, Reply)
import Pursc.HTTP.Middleware (Middleware, findHeader)

-- | Headers added to every file the server answers with, by name: one that shares a name with a header the server
-- | sets itself, such as `cache-control`, replaces it.
type Options = { headers :: Array Header }

foreign import serveFileFx
  :: Reply
  -> String
  -> String
  -> String
  -> String
  -> Boolean
  -> Boolean
  -> Array String
  -> Effect Boolean

-- | Serves the files under a directory, and hands every other request to the next handler.
static :: String -> Middleware
static = files { headers: [] } false

-- | `static` for a single-page app: a page request (`Accept: text/html`, as browsers navigate) whose last path
-- | segment has no extension and names no file gets the directory's `index.html`, so client-side routes load the
-- | app while API calls still reach the next handler.
spa :: String -> Middleware
spa = files { headers: [] } true

-- | `static` with headers of your own on each file, such as `securityHeaders`.
staticWith :: Options -> String -> Middleware
staticWith options = files options false

-- | `spa` with headers of your own on each file, such as `securityHeaders`.
spaWith :: Options -> String -> Middleware
spaWith options = files options true

-- | A starting point for a site served over HTTPS: no MIME sniffing, no framing, no referrer beyond the origin, and
-- | the browser's own features only.
securityHeaders :: Array Header
securityHeaders =
  [ { name: "strict-transport-security", value: "max-age=31536000; includeSubDomains" }
  , { name: "x-content-type-options", value: "nosniff" }
  , { name: "x-frame-options", value: "DENY" }
  , { name: "referrer-policy", value: "strict-origin-when-cross-origin" }
  , { name: "permissions-policy", value: "camera=(), microphone=(), geolocation=()" }
  ]

files :: Options -> Boolean -> String -> Middleware
files options fallback root next req r
  | req.method == "GET" || req.method == "HEAD" = do
      let page = maybe false (contains (Pattern "text/html")) (findHeader "accept" req.headers)
      served <- serveFileFx r root req.path
        (fromMaybe "" (findHeader "if-none-match" req.headers))
        (fromMaybe "" (findHeader "accept-encoding" req.headers))
        (fallback && page)
        (req.method == "HEAD")
        (concatMap (\h -> [ h.name, h.value ]) options.headers)
      unless served (next req r)
  | otherwise = next req r
