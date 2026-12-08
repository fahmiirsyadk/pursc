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
import Pursc.SQLite (DB, Value, asInt, asText, exec, execBatch, lastInsertRowId, query, queryOne, toParam, withDB)

type Note = { id :: Int, body :: String }
type Config = { dbPath :: String, port :: Int }

-- Pure JSON codecs

obj :: Array (Tuple String Json) -> Json
obj = fromObject <<< Object.fromFoldable

encodeNote :: Note -> Json
encodeNote n = obj
  [ Tuple "id" (fromNumber (Int.toNumber n.id))
  , Tuple "body" (fromString n.body)
  ]

decodeNote :: Array Value -> Maybe Note
decodeNote [ idV, bodyV ] = { id: _, body: _ } <$> asInt idV <*> asText bodyV
decodeNote _ = Nothing

-- Persistence queries

initSchema :: DB -> Effect Unit
initSchema db = execBatch db "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);"

listNotes :: DB -> Effect (Array Note)
listNotes db = mapMaybe decodeNote <$> query db "SELECT id, body FROM notes ORDER BY id" []

createNote :: DB -> String -> Effect Note
createNote db body = do
  _ <- exec db "INSERT INTO notes (body) VALUES (?)" [ toParam body ]
  { id: _, body: body } <$> lastInsertRowId db

findNote :: DB -> Int -> Effect (Maybe Note)
findNote db nid = (_ >>= decodeNote) <$> queryOne db "SELECT id, body FROM notes WHERE id = ?" [ toParam nid ]

deleteNote :: DB -> Int -> Effect Int
deleteNote db nid = exec db "DELETE FROM notes WHERE id = ?" [ toParam nid ]

-- HTTP responses & routes

jsonReply :: Reply -> Int -> Json -> Effect Unit
jsonReply r status j =
  reply r
    { status
    , headers: [ { name: "Content-Type", value: "application/json" } ]
    , body: stringify j
    }

notFound :: Reply -> Effect Unit
notFound r = jsonReply r 404 $ obj [ Tuple "error" (fromString "not found") ]

respondMaybe :: forall a. (a -> Json) -> Reply -> Maybe a -> Effect Unit
respondMaybe enc r = maybe (notFound r) (jsonReply r 200 <<< enc)

routes :: DB -> Array (Route Handler)
routes db =
  [ get (lit "health") \_ r ->
      jsonReply r 200 $ obj [ Tuple "ok" (fromBoolean true) ]
  , get (lit "notes") \_ r ->
      listNotes db >>= (jsonReply r 200 <<< fromArray <<< map encodeNote)
  , post (lit "notes") \req r ->
      createNote db req.body >>= (jsonReply r 201 <<< encodeNote)
  , get (lit "notes" </> int "id") \nid _ r ->
      findNote db nid >>= respondMaybe encodeNote r
  , delete (lit "notes" </> int "id") \nid _ r -> do
      n <- deleteNote db nid
      if n == 0 then notFound r else jsonReply r 200 $ obj [ Tuple "deleted" (fromNumber (Int.toNumber n)) ]
  ]

readConfig :: Effect Config
readConfig =
  { dbPath: _, port: _ }
    <$> (fromMaybe ":memory:" <$> lookupEnv "PURSC_DB")
    <*> (fromMaybe 8080 <<< (_ >>= Int.fromString) <$> lookupEnv "PURSC_PORT")

main :: Effect Unit
main = do
  cfg <- readConfig
  withDB cfg.dbPath \db -> do
    initSchema db
    serveReply cfg.port (dispatch (routes db) (const notFound))
