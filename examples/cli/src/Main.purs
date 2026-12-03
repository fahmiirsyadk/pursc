module Main where

import Prelude

import Data.Maybe (Maybe(..), maybe)
import Effect (Effect)
import Effect.Console (log)
import Node.Buffer (Buffer)
import Node.Buffer as Buffer
import Node.FS.Sync (copyFile, readFile)
import Node.Process (argv)

countLines :: Buffer -> Int -> Int -> Int -> Effect Int
countLines buf size i acc
  | i >= size = pure acc
  | otherwise = do
      c <- Buffer.getAtOffset i buf
      countLines buf size (i + 1) (if c == Just 10 then acc + 1 else acc)

isSpace :: Maybe Int -> Boolean
isSpace = maybe false (\c -> c == 32 || c == 9 || c == 10 || c == 13)

countWords :: Buffer -> Int -> Int -> Boolean -> Int -> Effect Int
countWords buf size i inWord acc
  | i >= size = pure acc
  | otherwise = do
      c <- Buffer.getAtOffset i buf
      let space = isSpace c
      countWords buf size (i + 1) (not space) (if not space && not inWord then acc + 1 else acc)

count :: String -> Effect Unit
count file = do
  buf <- readFile file
  size <- Buffer.size buf
  lines <- countLines buf size 0 0
  words <- countWords buf size 0 false 0
  log (show lines <> " " <> show words <> " " <> show size <> " " <> file)

main :: Effect Unit
main = do
  args <- argv
  case args of
    [ _, _, "copy", from, to ] -> copyFile from to
    [ _, _, file ] -> count file
    _ -> log "usage: cli FILE | cli copy FROM TO"
