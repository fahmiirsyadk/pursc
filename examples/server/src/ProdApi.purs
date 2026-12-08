-- | Production full-stack API server combining Pursc.PG, Pursc.HTTP.{Routes,Middleware}, and Pursc.Crypto.
module ProdApi where

import Prelude

import Data.Argonaut.Core (Json, fromArray, fromBoolean, fromNumber, fromObject, fromString, stringify)
import Data.Array (mapMaybe)
import Data.Foldable (traverse_)
import Data.Int as Int
import Data.Maybe (Maybe(..), fromMaybe, maybe)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Aff (Aff, Fiber, attempt, forkAff, joinFiber, launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Effect.Ref (Ref)
import Effect.Ref as Ref
import Foreign.Object as Object
import Node.Process (lookupEnv)
import Pursc.Crypto as Crypto
import Pursc.HTTP (Request, Response, serveReply)
import Pursc.HTTP.Middleware (ResponseMiddleware, defaultCors, withAff, withAuth, withCors, withLogging)
import Pursc.HTTP.Routes (Route, delete, get, int, lit, match, post, (</>))
import Pursc.PG (Conn, Pool, Value, asInt, asText, connQueryOne, exec, execBatch, query, toParam, withTransaction)
import Pursc.PG as PG

type Item = { id :: Int, externalId :: String, body :: String }
type Config = { dbUrl :: String, token :: String, port :: Int }

obj :: Array (Tuple String Json) -> Json
obj = fromObject <<< Object.fromFoldable

jsonRes :: Int -> Json -> Response
jsonRes status j =
  { status
  , headers: [ { name: "Content-Type", value: "application/json" } ]
  , body: stringify j
  }

jsonErr :: Int -> String -> Response
jsonErr status msg = jsonRes status (obj [ Tuple "error" (fromString msg) ])

encodeItem :: Item -> Json
encodeItem it = obj
  [ Tuple "id" (fromNumber (Int.toNumber it.id))
  , Tuple "externalId" (fromString it.externalId)
  , Tuple "body" (fromString it.body)
  ]

decodeItem :: Array Value -> Maybe Item
decodeItem [ idV, extV, bodyV ] = { id: _, externalId: _, body: _ } <$> asInt idV <*> asText extV <*> asText bodyV
decodeItem _ = Nothing

initSchema :: Pool -> Aff Unit
initSchema pool = execBatch pool """
  CREATE TABLE IF NOT EXISTS api_items (
    id SERIAL PRIMARY KEY,
    external_id TEXT NOT NULL,
    body TEXT NOT NULL
  );
"""

listItems :: Pool -> Aff (Array Item)
listItems pool = mapMaybe decodeItem <$> query pool "SELECT id, external_id, body FROM api_items ORDER BY id" []

createItem :: Pool -> String -> Aff (Maybe Item)
createItem pool body = withTransaction pool \conn -> do
  extId <- liftEffect Crypto.randomUUID
  insertRow conn extId body
  where
  insertRow :: Conn -> String -> String -> Aff (Maybe Item)
  insertRow conn extId b =
    (_ >>= decodeItem) <$> connQueryOne conn
      "INSERT INTO api_items (external_id, body) VALUES ($1, $2) RETURNING id, external_id, body"
      [ toParam extId, toParam b ]

deleteItem :: Pool -> Int -> Aff Int
deleteItem pool iid = exec pool "DELETE FROM api_items WHERE id = $1" [ toParam iid ]

routes :: Aff Pool -> Array (Route (Request -> Aff Response))
routes getPool =
  [ get (lit "items") \_ -> getPool >>= listItems <#> jsonRes 200 <<< fromArray <<< map encodeItem
  , post (lit "items") \req -> do
      pool <- getPool
      maybe (jsonErr 500 "insert failed") (jsonRes 201 <<< encodeItem) <$> createItem pool req.body
  , delete (lit "items" </> int "id") \iid _ -> do
      n <- getPool >>= flip deleteItem iid
      pure $ if n == 0 then jsonErr 404 "not found" else jsonRes 200 (obj [ Tuple "deleted" (fromNumber (Int.toNumber n)) ])
  ]

lazyPool :: Config -> Ref (Maybe (Fiber Pool)) -> Aff Pool
lazyPool cfg poolRef = do
  mFiber <- liftEffect (Ref.read poolRef)
  fiber <- case mFiber of
    Just f -> pure f
    Nothing -> do
      f <- forkAff do
        pool <- PG.connect cfg.dbUrl
        initSchema pool
        pure pool
      liftEffect (Ref.write (Just f) poolRef)
      pure f
  joinFiber fiber

dispatchAff :: Array (Route (Request -> Aff Response)) -> Request -> Aff Response
dispatchAff rs req = case match rs req.method req.path of
  Just h -> h req
  Nothing -> pure (jsonErr 404 "not found")

readConfig :: Effect Config
readConfig =
  { dbUrl: _, token: _, port: _ }
    <$> (fromMaybe "postgres://postgres:postgres@127.0.0.1:5432/postgres" <$> lookupEnv "DATABASE_URL")
    <*> (fromMaybe "dev-token" <$> lookupEnv "API_TOKEN")
    <*> (fromMaybe 8080 <<< (_ >>= Int.fromString) <$> lookupEnv "PORT")

main :: Effect Unit
main = do
  cfg <- readConfig
  poolRef <- Ref.new Nothing
  let
    authStack :: ResponseMiddleware
    authStack =
      withLogging log
        <<< withCors defaultCors
        <<< withAuth (\tok -> pure (Crypto.timingSafeEqual tok cfg.token))

    authedApp :: Request -> Aff Response
    authedApp = authStack (dispatchAff (routes (lazyPool cfg poolRef)))

    handler :: Request -> Aff Response
    handler req
      | req.method == "GET" && req.path == "/health" = pure (jsonRes 200 (obj [ Tuple "ok" (fromBoolean true) ]))
      | otherwise = authedApp req

  serveReply cfg.port (withAff handler)
  mFiber <- Ref.read poolRef
  Ref.write Nothing poolRef
  case mFiber of
    Just f -> launchAff_ (attempt (joinFiber f) >>= traverse_ PG.close)
    Nothing -> pure unit
