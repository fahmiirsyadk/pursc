module Pursc.HTTP where

import Prelude

import Effect (Effect)

type Request = { method :: String, path :: String, body :: String }

type Response = { status :: Int, headers :: Array { name :: String, value :: String }, body :: String }

foreign import serve :: Int -> (Request -> Effect Response) -> Effect Unit
