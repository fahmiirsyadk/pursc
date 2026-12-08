-- | Async PostgreSQL client and connection pool for native binaries (`tokio-postgres` on pursc, `pg` on Node.js).
-- |
-- | Connection strings take libpq's TLS options, so managed databases connect as given:
-- | `sslmode=require` encrypts, `verify-full` also authenticates the server against `sslrootcert` (a PEM file,
-- | or the bundled web roots by default), and `channel_binding=require` binds SCRAM to the TLS session.
module Pursc.PG
  ( Pool
  , Conn
  , Param
  , Value(..)
  , class ToParam
  , toParam
  , nullParam
  , boolParam
  , intParam
  , numParam
  , textParam
  , asBool
  , asInt
  , asNum
  , asText
  , connect
  , connectPool
  , close
  , withPool
  , exec
  , execBatch
  , query
  , queryOne
  , withTransaction
  , connExec
  , connQuery
  , connQueryOne
  ) where

import Prelude

import Data.Array as Array
import Data.Either (Either(..))
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Aff (Aff, attempt, bracket, effectCanceler, error, makeAff, throwError)

foreign import data Pool :: Type
foreign import data Conn :: Type
foreign import data Param :: Type

data Value
  = Null
  | BoolVal Boolean
  | IntVal Int
  | NumVal Number
  | TextVal String

derive instance eqValue :: Eq Value

instance showValue :: Show Value where
  show Null = "Null"
  show (BoolVal b) = "BoolVal " <> show b
  show (IntVal n) = "IntVal " <> show n
  show (NumVal x) = "NumVal " <> show x
  show (TextVal s) = "TextVal " <> show s

foreign import mkParamImpl :: forall a. Int -> a -> Param

nullParam :: Param
nullParam = mkParamImpl 0 unit

boolParam :: Boolean -> Param
boolParam = mkParamImpl 1

intParam :: Int -> Param
intParam = mkParamImpl 2

numParam :: Number -> Param
numParam = mkParamImpl 3

textParam :: String -> Param
textParam = mkParamImpl 4

class ToParam a where
  toParam :: a -> Param

instance toParamParam :: ToParam Param where
  toParam = identity

instance toParamBoolean :: ToParam Boolean where
  toParam = boolParam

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
  toParam (BoolVal b) = boolParam b
  toParam (IntVal n) = intParam n
  toParam (NumVal x) = numParam x
  toParam (TextVal s) = textParam s

asBool :: Value -> Maybe Boolean
asBool (BoolVal b) = Just b
asBool _ = Nothing

asInt :: Value -> Maybe Int
asInt (IntVal n) = Just n
asInt _ = Nothing

asNum :: Value -> Maybe Number
asNum (NumVal x) = Just x
asNum _ = Nothing

asText :: Value -> Maybe String
asText (TextVal s) = Just s
asText _ = Nothing

type AsyncCb a = (a -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)

affCall :: forall a. AsyncCb a -> Aff a
affCall fx = makeAff \k -> effectCanceler <$> fx (k <<< Right) (k <<< Left <<< error)

foreign import connectFx :: Int -> String -> AsyncCb Pool
foreign import closeFx :: Pool -> AsyncCb Unit
foreign import execFx :: Pool -> String -> Array Param -> AsyncCb Int
foreign import execBatchFx :: Pool -> String -> AsyncCb Unit
foreign import queryFx :: Value -> (Boolean -> Value) -> (Int -> Value) -> (Number -> Value) -> (String -> Value) -> Pool -> String -> Array Param -> AsyncCb (Array (Array Value))
foreign import checkoutFx :: Pool -> AsyncCb Conn
foreign import releaseFx :: Conn -> AsyncCb Unit
foreign import connExecFx :: Conn -> String -> Array Param -> AsyncCb Int
foreign import connQueryFx :: Value -> (Boolean -> Value) -> (Int -> Value) -> (Number -> Value) -> (String -> Value) -> Conn -> String -> Array Param -> AsyncCb (Array (Array Value))

-- | Connects a pool with the default maximum of 10 concurrent connections.
connect :: String -> Aff Pool
connect = connectPool 10

connectPool :: Int -> String -> Aff Pool
connectPool maxSize url = affCall (connectFx maxSize url)

close :: Pool -> Aff Unit
close pool = affCall (closeFx pool)

withPool :: forall a. String -> (Pool -> Aff a) -> Aff a
withPool url = bracket (connect url) close

exec :: Pool -> String -> Array Param -> Aff Int
exec pool sql params = affCall (execFx pool sql params)

execBatch :: Pool -> String -> Aff Unit
execBatch pool sql = affCall (execBatchFx pool sql)

query :: Pool -> String -> Array Param -> Aff (Array (Array Value))
query pool sql params = affCall (queryFx Null BoolVal IntVal NumVal TextVal pool sql params)

queryOne :: Pool -> String -> Array Param -> Aff (Maybe (Array Value))
queryOne pool sql params = Array.head <$> query pool sql params

connExec :: Conn -> String -> Array Param -> Aff Int
connExec conn sql params = affCall (connExecFx conn sql params)

connQuery :: Conn -> String -> Array Param -> Aff (Array (Array Value))
connQuery conn sql params = affCall (connQueryFx Null BoolVal IntVal NumVal TextVal conn sql params)

connQueryOne :: Conn -> String -> Array Param -> Aff (Maybe (Array Value))
connQueryOne conn sql params = Array.head <$> connQuery conn sql params

-- | Runs `action` inside `BEGIN ... COMMIT` on a dedicated checked-out connection, rolling back on error.
withTransaction :: forall a. Pool -> (Conn -> Aff a) -> Aff a
withTransaction pool action = bracket (affCall (checkoutFx pool)) (\c -> affCall (releaseFx c)) \conn -> do
  _ <- connExec conn "BEGIN" []
  res <- attempt (action conn)
  case res of
    Left err -> do
      _ <- attempt (connExec conn "ROLLBACK" [])
      throwError err
    Right val -> do
      _ <- connExec conn "COMMIT" []
      pure val
