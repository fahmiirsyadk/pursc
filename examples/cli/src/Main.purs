module Main where

import Prelude

import Data.Foldable (foldl)
import Data.Maybe (Maybe(..), maybe)
import Effect (Effect)
import Effect.Console (log)
import Node.Buffer as Buffer
import Node.FS.Sync (copyFile, readFile)
import Node.Process (argv)

data Command
  = Copy String String
  | Count String

type Counts =
  { lines :: Int
  , words :: Int
  , bytes :: Int
  , inWord :: Boolean
  }

parseArgs :: Array String -> Maybe Command
parseArgs [ _, _, "copy", from, to ] = Just (Copy from to)
parseArgs [ _, _, file ] = Just (Count file)
parseArgs _ = Nothing

isSpace :: Int -> Boolean
isSpace c = c == 32 || c == 9 || c == 10 || c == 13

emptyCounts :: Counts
emptyCounts = { lines: 0, words: 0, bytes: 0, inWord: false }

stepByte :: Counts -> Int -> Counts
stepByte acc c =
  let
    space = isSpace c
  in
    { lines: if c == 10 then acc.lines + 1 else acc.lines
    , words: if not space && not acc.inWord then acc.words + 1 else acc.words
    , bytes: acc.bytes + 1
    , inWord: not space
    }

countBytes :: Array Int -> Counts
countBytes = foldl stepByte emptyCounts

formatCounts :: String -> Counts -> String
formatCounts file c = show c.lines <> " " <> show c.words <> " " <> show c.bytes <> " " <> file

runCommand :: Command -> Effect Unit
runCommand (Copy from to) = copyFile from to
runCommand (Count file) =
  readFile file
    >>= Buffer.toArray
    <#> (formatCounts file <<< countBytes)
    >>= log

main :: Effect Unit
main = argv >>= maybe (log "usage: cli FILE | cli copy FROM TO") runCommand <<< parseArgs
