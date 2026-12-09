module FetchClient where

import Prelude

import Data.Either (either)
import Data.Time.Duration (Milliseconds(..))
import Effect (Effect)
import Effect.Aff (attempt, launchAff_)
import Effect.Class.Console (log)
import Effect.Exception (message)
import Node.Buffer.Immutable as Buffer
import Pursc.HTTP.Client (fetch, fetchBytes, timeout)

-- | Against StaticServer on 8080: a binary file as bytes, and a request to a listener on 8099 that never answers,
-- | cut by `timeout`.
main :: Effect Unit
main = launchAff_ do
  r <- fetchBytes (get "http://127.0.0.1:8080/assets/logo.png")
  let b = Buffer.fromArrayBuffer r.body
  log (show r.status <> " " <> show (Buffer.size b) <> " " <> show (Buffer.toArray (Buffer.slice 0 8 b)))
  late <- attempt (timeout (Milliseconds 300.0) (fetch (get "http://127.0.0.1:8099/")))
  log (either message (const "answered") late)
  page <- timeout (Milliseconds 5000.0) (fetch (get "http://127.0.0.1:8080/"))
  log (show page.status)
  where
  get url = { method: "GET", url, headers: [], body: "" }
