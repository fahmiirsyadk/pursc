-- | The HTTP client and URL encoding, usable from native programs, Node.js and browsers alike: nothing here
-- | needs a server, so browser code can import it, `Pursc.HTTP.Path` and `Pursc.HTTP.Api` without Node.js modules.
module Pursc.HTTP.Client
  ( Header
  , Response
  , FetchRequest
  , BytesResponse
  , fetch
  , fetchBytes
  , fetchText
  , timeout
  , percentDecode
  , percentEncode
  ) where

import Prelude

import Data.ArrayBuffer.Types (ArrayBuffer)
import Data.Either (Either(..), either)
import Data.Maybe (Maybe(..))
import Data.Time.Duration (Milliseconds(..))
import Effect (Effect)
import Effect.Aff (Aff, attempt, delay, effectCanceler, forkAff, joinFiber, killFiber, makeAff, nonCanceler, throwError)
import Effect.Exception (error)

type Header = { name :: String, value :: String }

type Response = { status :: Int, headers :: Array Header, body :: String }

-- | A response whose body is the bytes as they arrived, for an image, an archive or anything not UTF-8.
type BytesResponse = { status :: Int, headers :: Array Header, body :: ArrayBuffer }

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

foreign import fetchBytesFx :: String -> String -> Array Header -> String -> (BytesResponse -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)

-- | `fetch`, with the body as an `ArrayBuffer` (`Node.Buffer.Immutable.fromArrayBuffer` makes it a buffer).
fetchBytes :: FetchRequest -> Aff BytesResponse
fetchBytes req = makeAff \k -> do
  cancel <- fetchBytesFx req.method req.url req.headers req.body (k <<< Right) (k <<< Left <<< error)
  pure (effectCanceler cancel)

-- | Fails with "timed out after N ms" unless `aff` finishes within `ms`, killing it, which cancels a `fetch` or
-- | `fetchBytes` in flight: `timeout (Milliseconds 2000.0) (fetch req)`. `PURSC_FETCH_TIMEOUT_MS` still bounds
-- | every native request, so a longer timeout needs that raised too.
timeout :: forall a. Milliseconds -> Aff a -> Aff a
timeout (Milliseconds ms) aff = do
  fiber <- forkAff aff
  timer <- forkAff (delay (Milliseconds ms) *> killFiber (error ("timed out after " <> show ms <> " ms")) fiber)
  result <- attempt (joinFiber fiber)
  killFiber (error "finished") timer
  either throwError pure result

foreign import percentDecodeImpl :: (String -> Maybe String) -> Maybe String -> String -> Maybe String

-- | `decodeURIComponent`: `Nothing` for a bad `%` escape or escaped bytes that are not UTF-8.
percentDecode :: String -> Maybe String
percentDecode = percentDecodeImpl Just Nothing

-- | `encodeURIComponent`.
foreign import percentEncode :: String -> String
