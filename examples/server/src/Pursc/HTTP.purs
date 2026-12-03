module Pursc.HTTP where

import Prelude

import Data.Either (Either(..), either)
import Effect (Effect)
import Effect.Aff (Aff, makeAff, nonCanceler)
import Effect.Exception (Error, error)

type Request = { method :: String, path :: String, body :: String }

type Response = { status :: Int, headers :: Array { name :: String, value :: String }, body :: String }

foreign import serve :: Int -> (Request -> Effect Response) -> Effect Unit

foreign import serveAsync :: Int -> (Request -> (Response -> Effect Unit) -> Effect Unit) -> Effect Unit

foreign import runAffFx :: forall a. (Either Error a -> Effect Unit) -> Aff a -> Effect Unit

serveAff :: Int -> (Request -> Aff Response) -> Effect Unit
serveAff port handler = serveAsync port \req respond ->
  runAffFx (either (const (respond { status: 500, headers: [], body: "Internal Server Error" })) respond) (handler req)

foreign import fetchTextFx :: String -> (String -> Effect Unit) -> (String -> Effect Unit) -> Effect Unit

fetchText :: String -> Aff String
fetchText url = makeAff \k -> do
  fetchTextFx url (k <<< Right) (k <<< Left <<< error)
  pure nonCanceler
