module NumBench where

import Prelude
import Data.Int (toNumber)
import Effect (Effect)
import Effect.Console (log)

mandel :: Number -> Number -> Int
mandel cr ci = go 0.0 0.0 0
  where
  go x y i
    | i >= 100 = i
    | x * x + y * y > 4.0 = i
    | otherwise = go (x * x - y * y + cr) (2.0 * x * y + ci) (i + 1)

grid :: Int -> Int -> Int -> Int
grid n r acc
  | r >= n = acc
  | otherwise = grid n (r + 1) (row n r 0 acc)

row :: Int -> Int -> Int -> Int -> Int
row n r c acc
  | c >= n = acc
  | otherwise = row n r (c + 1) (acc + mandel (toNumber c * 3.0 / toNumber n - 2.0) (toNumber r * 2.0 / toNumber n - 1.0))

main :: Effect Unit
main = log (show (grid 400 0 0))
