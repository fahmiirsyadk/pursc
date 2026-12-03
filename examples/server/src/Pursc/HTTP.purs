module Pursc.HTTP where

import Prelude

import Data.Either (Either(..))
import Effect (Effect)
import Effect.Aff (Aff, attempt, launchAff_, makeAff, nonCanceler)
import Effect.Class (liftEffect)
import Effect.Exception (error)

type Request = { method :: String, path :: String, body :: String }

type Response = { status :: Int, headers :: Array { name :: String, value :: String }, body :: String }

foreign import serve :: Int -> (Request -> Effect Response) -> Effect Unit

foreign import serveAsync :: Int -> (Request -> (Response -> Effect Unit) -> Effect Unit) -> Effect Unit

serveAff :: Int -> (Request -> Aff Response) -> Effect Unit
serveAff port handler = serveAsync port \req respond -> launchAff_ do
  res <- attempt (handler req)
  liftEffect $ respond case res of
    Right r -> r
    Left _ -> { status: 500, headers: [], body: "Internal Server Error" }

foreign import fetchTextFx :: String -> (String -> Effect Unit) -> (String -> Effect Unit) -> Effect Unit

fetchText :: String -> Aff String
fetchText url = makeAff \k -> do
  fetchTextFx url (k <<< Right) (k <<< Left <<< error)
  pure nonCanceler
