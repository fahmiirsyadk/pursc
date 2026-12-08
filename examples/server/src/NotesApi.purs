module NotesApi where

import Prelude

import Data.Argonaut.Core (Json, fromArray, fromBoolean, fromNumber, fromObject, fromString, stringify)
import Data.Array (mapMaybe)
import Data.Int as Int
import Data.Maybe (Maybe(..), fromMaybe, maybe)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Foreign.Object as Object
import Node.Process (lookupEnv)
import Pursc.HTTP (Reply, reply, serveReply)
import Pursc.HTTP.Routes (Handler, Route, delete, dispatch, get, int, lit, post, (</>))
import Pursc.SQLite (DB, Value, asInt, asText, close, exec, execBatch, lastInsertRowId, open, query, queryOne, toParam)

jsonReply :: Reply -> Int -> Json -> Effect Unit
jsonReply r status j =
  reply r
    { status
    , headers: [ { name: "Content-Type", value: "application/json" } ]
    , body: stringify j
    }

obj :: Array (Tuple String Json) -> Json
obj = fromObject <<< Object.fromFoldable

notFound :: Reply -> Effect Unit
notFound r = jsonReply r 404 $ obj [ Tuple "error" (fromString "not found") ]

noteJson :: Int -> String -> Json
noteJson id body = obj
  [ Tuple "id" (fromNumber (Int.toNumber id))
  , Tuple "body" (fromString body)
  ]

rowToJson :: Array Value -> Maybe Json
rowToJson [ idV, bodyV ] = noteJson <$> asInt idV <*> asText bodyV
rowToJson _ = Nothing

routes :: DB -> Array (Route Handler)
routes db =
  [ get (lit "health") \_ r ->
      jsonReply r 200 $ obj [ Tuple "ok" (fromBoolean true) ]
  , get (lit "notes") \_ r -> do
      rows <- query db "SELECT id, body FROM notes ORDER BY id" []
      jsonReply r 200 $ fromArray (mapMaybe rowToJson rows)
  , post (lit "notes") \req r -> do
      _ <- exec db "INSERT INTO notes (body) VALUES (?)" [ toParam req.body ]
      rid <- lastInsertRowId db
      jsonReply r 201 (noteJson rid req.body)
  , get (lit "notes" </> int "id") \nid _ r -> do
      hit <- queryOne db "SELECT id, body FROM notes WHERE id = ?" [ toParam nid ]
      maybe (notFound r) (jsonReply r 200) (hit >>= rowToJson)
  , delete (lit "notes" </> int "id") \nid _ r -> do
      deleted <- exec db "DELETE FROM notes WHERE id = ?" [ toParam nid ]
      if deleted == 0 then
        notFound r
      else
        jsonReply r 200 $ obj [ Tuple "deleted" (fromNumber (Int.toNumber deleted)) ]
  ]

main :: Effect Unit
main = do
  dbPath <- fromMaybe ":memory:" <$> lookupEnv "PURSC_DB"
  portStr <- lookupEnv "PURSC_PORT"
  let port = fromMaybe 8080 (portStr >>= Int.fromString)
  db <- open dbPath
  execBatch db "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);"
  serveReply port (dispatch (routes db) \_ r -> notFound r)
  close db
