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
  , execBatch
  , lastInsertRowId
  , query
  , queryOne
  , asInt
  , asNum
  , asText
  , withDB
  , withTransaction
  ) where

import Prelude

import Data.Array as Array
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
foreign import execBatchImpl :: DB -> String -> Effect Unit
foreign import lastInsertRowIdImpl :: DB -> Effect Int
foreign import queryImpl :: Value -> (Int -> Value) -> (Number -> Value) -> (String -> Value) -> DB -> String -> Array Param -> Effect (Array (Array Value))

open :: String -> Effect DB
open = openImpl

close :: DB -> Effect Unit
close = closeImpl

exec :: DB -> String -> Array Param -> Effect Int
exec = execImpl

execBatch :: DB -> String -> Effect Unit
execBatch = execBatchImpl

lastInsertRowId :: DB -> Effect Int
lastInsertRowId = lastInsertRowIdImpl

query :: DB -> String -> Array Param -> Effect (Array (Array Value))
query = queryImpl Null IntVal NumVal TextVal

queryOne :: DB -> String -> Array Param -> Effect (Maybe (Array Value))
queryOne db sql params = Array.head <$> query db sql params

asInt :: Value -> Maybe Int
asInt (IntVal n) = Just n
asInt _ = Nothing

asNum :: Value -> Maybe Number
asNum (NumVal x) = Just x
asNum _ = Nothing

asText :: Value -> Maybe String
asText (TextVal s) = Just s
asText _ = Nothing

withDB :: forall a. String -> (DB -> Effect a) -> Effect a
withDB path action = do
  db <- open path
  res <- catchException (\err -> close db *> throwException err) (action db)
  close db
  pure res

withTransaction :: forall a. DB -> Effect a -> Effect a
withTransaction db action = do
  _ <- exec db "BEGIN" []
  res <- catchException (\err -> exec db "ROLLBACK" [] *> throwException err) action
  _ <- exec db "COMMIT" []
  pure res
