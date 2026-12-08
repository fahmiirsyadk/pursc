-- | Bundled SQLite bindings for native binaries (backed by rusqlite in pursc and node:sqlite on Node.js).
module Pursc.SQLite
  ( DB
  , Param
  , Value(..)
  , class ToParam
  , toParam
  , nullParam
  , intParam
  , numParam
  , textParam
  , open
  , close
  , exec
  , query
  , withTransaction
  ) where

import Prelude

import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Exception (catchException, throwException)
import Unsafe.Coerce (unsafeCoerce)

foreign import data DB :: Type
foreign import data Param :: Type

data Value
  = Null
  | IntVal Int
  | NumVal Number
  | TextVal String

derive instance eqValue :: Eq Value

instance showValue :: Show Value where
  show Null = "Null"
  show (IntVal n) = "IntVal " <> show n
  show (NumVal x) = "NumVal " <> show x
  show (TextVal s) = "TextVal " <> show s

foreign import nullParam :: Param

intParam :: Int -> Param
intParam = unsafeCoerce

numParam :: Number -> Param
numParam = unsafeCoerce

textParam :: String -> Param
textParam = unsafeCoerce

class ToParam a where
  toParam :: a -> Param

instance toParamParam :: ToParam Param where
  toParam = identity

instance toParamInt :: ToParam Int where
  toParam = intParam

instance toParamNumber :: ToParam Number where
  toParam = numParam

instance toParamString :: ToParam String where
  toParam = textParam

instance toParamMaybe :: ToParam a => ToParam (Maybe a) where
  toParam Nothing = nullParam
  toParam (Just a) = toParam a

instance toParamValue :: ToParam Value where
  toParam Null = nullParam
  toParam (IntVal n) = intParam n
  toParam (NumVal x) = numParam x
  toParam (TextVal s) = textParam s

foreign import openImpl :: String -> Effect DB
foreign import closeImpl :: DB -> Effect Unit
foreign import execImpl :: DB -> String -> Array Param -> Effect Int
foreign import queryImpl :: Value -> (Int -> Value) -> (Number -> Value) -> (String -> Value) -> DB -> String -> Array Param -> Effect (Array (Array Value))

open :: String -> Effect DB
open = openImpl

close :: DB -> Effect Unit
close = closeImpl

exec :: DB -> String -> Array Param -> Effect Int
exec = execImpl

query :: DB -> String -> Array Param -> Effect (Array (Array Value))
query = queryImpl Null IntVal NumVal TextVal

withTransaction :: forall a. DB -> Effect a -> Effect a
withTransaction db action = do
  _ <- exec db "BEGIN" []
  res <- catchException (\err -> exec db "ROLLBACK" [] *> throwException err) action
  _ <- exec db "COMMIT" []
  pure res
