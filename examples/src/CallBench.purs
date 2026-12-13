module CallBench where

-- | Calls of functions passed as values, with two arguments: a fold over a list, a sort, a zip, functions
-- | picked from an array, and maps keyed by a type with its own `Ord`. CI checks how many cells a `--checked` run
-- | allocates, which counts the partial applications that such calls used to build.

import Prelude

import Data.Array as A
import Data.Foldable (foldl, foldr)
import Data.List as L
import Data.Map as M
import Data.Maybe (fromMaybe)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Console (log)

newtype Key = Key { a :: Int, b :: Int }

instance Eq Key where
  eq (Key x) (Key y) = x.a == y.a && x.b == y.b

instance Ord Key where
  compare (Key x) (Key y) = case compare x.a y.a of
    EQ -> compare x.b y.b
    o -> o

ops :: Array (Int -> Int -> Int)
ops = [ (+), (\a b -> a * 3 + b), \a b -> if a > b then a - b else b - a, max ]

pick :: Int -> (Int -> Int -> Int)
pick i = fromMaybe (+) (A.index ops (i `mod` 4))

run :: Int -> Int -> Int
run 0 acc = acc
run n acc = run (n - 1) ((pick n) acc n `mod` 1000003)

main :: Effect Unit
main = do
  let xs = L.range 1 2000000
  log $ show $ foldl (\acc x -> (acc + x * 7) `mod` 1000003) 0 xs
  log $ show $ foldr (\x acc -> (acc * 31 + x) `mod` 1000003) 1 xs
  let ys = A.range 1 1000000
  log $ show $ A.length (A.sortBy (\a b -> compare (b `mod` 1009) (a `mod` 1009)) ys)
  log $ show $ foldl (+) 0 (A.zipWith (\a b -> a * b `mod` 7) ys (A.reverse ys))
  log $ show $ run 3000000 0
  let m = foldl (\acc i -> M.insert (Key { a: i `mod` 997, b: i }) i acc) M.empty (A.range 1 200000)
  log $ show $ M.size m
  log $ show $ foldl (\acc (Tuple _ v) -> acc + v) 0 (M.toUnfoldable m :: Array (Tuple Key Int))
