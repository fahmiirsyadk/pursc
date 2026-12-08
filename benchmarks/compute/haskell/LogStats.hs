{-# LANGUAGE BangPatterns #-}
{-# LANGUAGE OverloadedStrings #-}
module Main where

import Data.Foldable (foldl', forM_)
import qualified Data.Map.Strict as Map
import qualified Data.Text as T
import qualified Data.Text.IO as TIO

step :: (Int, Map.Map T.Text Int) -> T.Text -> (Int, Map.Map T.Text Int)
step (!total, !counts) line
  | T.null line = (total, counts)
  | otherwise = case T.splitOn " " line of
      (_ : route : status : _) ->
        let key = route <> " " <> status
        in (total + 1, Map.insertWith (+) key 1 counts)
      _ -> (total, counts)

main :: IO ()
main = do
  text <- TIO.readFile "benchmarks/compute/tmp/access.log"
  let (total, counts) = foldl' step (0, Map.empty) (T.splitOn "\n" text)
  putStrLn ("total " <> show total)
  forM_ (Map.toAscList counts) $ \(k, v) ->
    TIO.putStrLn (k <> " " <> T.pack (show v))
