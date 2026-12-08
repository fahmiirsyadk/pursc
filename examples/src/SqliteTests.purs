module SqliteTests where

import Prelude

import Data.Either (isLeft)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Console (log)
import Effect.Exception (error, throwException, try)
import Pursc.SQLite (Value(..), asInt, asNum, asText, exec, execBatch, intParam, lastInsertRowId, nullParam, numParam, query, queryOne, textParam, toParam, withDB, withTransaction)

main :: Effect Unit
main = do
  withDB ":memory:" \db -> do
    c0 <- exec db "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, score REAL, note TEXT)" []
    log $ "create: " <> show c0

    c1 <- exec db "INSERT INTO items (id, name, score, note) VALUES (?, ?, ?, ?)"
      [ toParam 1, toParam "alpha", toParam 1.5, toParam (Just "ok") ]
    c2 <- exec db "INSERT INTO items (id, name, score, note) VALUES (?, ?, ?, ?)"
      [ intParam 2, textParam "beta", numParam 2.25, nullParam ]
    c3 <- exec db "INSERT INTO items (id, name, score, note) VALUES (?, ?, ?, ?)"
      [ toParam (IntVal 3), toParam (TextVal "gamma"), toParam (Null :: Value), toParam (Nothing :: Maybe String) ]
    log $ "inserts: " <> show [ c1, c2, c3 ]

    rows <- query db "SELECT id, name, score, note FROM items WHERE id >= ? ORDER BY id" [ toParam 1 ]
    log $ "rows: " <> show rows

    upd <- exec db "UPDATE items SET score = ? WHERE id = ?" [ toParam 9.5, toParam 2 ]
    log $ "updated: " <> show upd

    withTransaction db do
      _ <- exec db "INSERT INTO items (id, name, score, note) VALUES (?, ?, ?, ?)"
        [ toParam 4, toParam "committed", toParam 4.0, toParam "tx" ]
      pure unit

    rolledBack <- try $ withTransaction db do
      _ <- exec db "INSERT INTO items (id, name, score, note) VALUES (?, ?, ?, ?)"
        [ toParam 5, toParam "rolledback", toParam 5.0, nullParam ]
      throwException (error "boom")
    log $ "rollback failed as expected: " <> show (isLeft rolledBack)

    badSql <- try $ exec db "SELECT * FROM nonexistent_table" []
    log $ "bad sql failed as expected: " <> show (isLeft badSql)

    afterTx <- query db "SELECT id, name, score FROM items ORDER BY id" []
    log $ "after tx: " <> show afterTx

    execBatch db "CREATE TABLE log (id INTEGER PRIMARY KEY AUTOINCREMENT, tag TEXT); INSERT INTO log (tag) VALUES ('one'); INSERT INTO log (tag) VALUES ('two');"
    rid <- lastInsertRowId db
    log $ "rowid: " <> show rid
    oneHit <- queryOne db "SELECT tag FROM log WHERE id = ?" [ toParam rid ]
    oneMiss <- queryOne db "SELECT tag FROM log WHERE id = ?" [ toParam 999 ]
    log $ "queryOne: " <> show oneHit <> " / " <> show oneMiss
    log $ "decoders: " <> show (asInt (IntVal 7)) <> " " <> show (asNum (NumVal 3.25)) <> " " <> show (asText (TextVal "hi")) <> " " <> show (asInt Null)
  log "done"
