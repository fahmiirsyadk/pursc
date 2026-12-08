-- | Files for `serveReply` handlers, such as a web app's `dist/` beside its API:
-- |
-- | ```purescript
-- | main = serveReply 8080 (spa "dist" (dispatch api notFound))
-- | ```
-- |
-- | GET and HEAD requests naming a file under the directory get it, with its content type and an ETag that
-- | revalidates with 304; a directory gets its `index.html`. Other requests, and paths that would leave the
-- | directory, go to the next handler. A program built with `pursc build --embed dist` carries `dist/` and
-- | serves that copy, so it runs from anywhere.
module Pursc.HTTP.Static
  ( static
  , spa
  ) where

import Prelude

import Data.Maybe (fromMaybe, maybe)
import Data.String (Pattern(..), contains)
import Effect (Effect)
import Pursc.HTTP (Reply)
import Pursc.HTTP.Middleware (Middleware, findHeader)

foreign import serveFileFx :: Reply -> String -> String -> String -> Boolean -> Effect Boolean

-- | Serves the files under a directory, and hands every other request to the next handler.
static :: String -> Middleware
static = files false

-- | `static` for a single-page app: a page request (`Accept: text/html`, as browsers navigate) whose last path
-- | segment has no extension and names no file gets the directory's `index.html`, so client-side routes load the
-- | app while API calls still reach the next handler.
spa :: String -> Middleware
spa = files true

files :: Boolean -> String -> Middleware
files fallback root next req r
  | req.method == "GET" || req.method == "HEAD" = do
      let page = maybe false (contains (Pattern "text/html")) (findHeader "accept" req.headers)
      served <- serveFileFx r root req.path (fromMaybe "" (findHeader "if-none-match" req.headers)) (fallback && page)
      unless served (next req r)
  | otherwise = next req r
