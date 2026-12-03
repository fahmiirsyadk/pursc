module ListOps where

import Prelude
import Data.List (List(..), filter, foldl, range, reverse)
import Effect (Effect)
import Effect.Console (log)

mapL :: (Int -> Int) -> List Int -> List Int
mapL f = go Nil
  where
  go acc Nil = reverse acc
  go acc (Cons x xs) = go (Cons (f x) acc) xs

main :: Effect Unit
main = do
  let xs = range 1 2000000
  let ys = filter (\x -> x `mod` 3 == 0) (mapL (\x -> x * 2 + 1) xs)
  log (show (foldl (\a x -> (a + x) `mod` 1000000007) 0 ys))
