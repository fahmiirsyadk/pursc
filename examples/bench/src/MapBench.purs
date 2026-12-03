module MapBench where

import Prelude
import Data.Map as M
import Data.Maybe (fromMaybe)
import Effect (Effect)
import Effect.Console (log)

build :: Int -> M.Map Int Int -> M.Map Int Int
build 0 m = m
build n m = build (n - 1) (M.insert ((n * 7919) `mod` 1000003) n m)

lookups :: M.Map Int Int -> Int -> Int -> Int
lookups _ 0 acc = acc
lookups m n acc = lookups m (n - 1) ((acc + fromMaybe 0 (M.lookup ((n * 7919) `mod` 1000003) m)) `mod` 1000000007)

main :: Effect Unit
main = do
  let m = build 300000 M.empty
  log (show (M.size m) <> " " <> show (lookups m 300000 0))
