-- | The HTTP client and URL encoding, usable from native programs, Node.js and browsers alike: nothing here
-- | needs a server, so browser code can import it, `Pursc.HTTP.Path` and `Pursc.HTTP.Api` without Node.js modules.
module Pursc.HTTP.Client
  ( Header
  , Response
  , FetchRequest
  , fetch
  , fetchText
  , percentDecode
  , percentEncode
  ) where

import Prelude

import Data.Either (Either(..))
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Aff (Aff, effectCanceler, makeAff, nonCanceler)
import Effect.Exception (error)

type Header = { name :: String, value :: String }

type Response = { status :: Int, headers :: Array Header, body :: String }

type FetchRequest = { method :: String, url :: String, headers :: Array Header, body :: String }

foreign import fetchTextFx :: String -> (String -> Effect Unit) -> (String -> Effect Unit) -> Effect Unit

-- | GETs `url` (`http://` or `https://`) and gives the body. It fails on a network error or after
-- | `PURSC_FETCH_TIMEOUT_MS` (30 s by default); an HTTP error status still gives its body.
fetchText :: String -> Aff String
fetchText url = makeAff \k -> do
  fetchTextFx url (k <<< Right) (k <<< Left <<< error)
  pure nonCanceler

foreign import fetchFx :: String -> String -> Array Header -> String -> (Response -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)

-- | Sends a request and gives the whole response. Killing the fiber cancels the request.
fetch :: FetchRequest -> Aff Response
fetch req = makeAff \k -> do
  cancel <- fetchFx req.method req.url req.headers req.body (k <<< Right) (k <<< Left <<< error)
  pure (effectCanceler cancel)

foreign import percentDecodeImpl :: (String -> Maybe String) -> Maybe String -> String -> Maybe String

-- | `decodeURIComponent`: `Nothing` for a bad `%` escape or escaped bytes that are not UTF-8.
percentDecode :: String -> Maybe String
percentDecode = percentDecodeImpl Just Nothing

-- | `encodeURIComponent`.
foreign import percentEncode :: String -> String
