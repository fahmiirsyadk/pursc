module TrmcTests where

import Prelude
import Data.List (List(..), range, foldl)
import Data.Either (either)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Console (log)
import Effect.Exception (message, try)
import Effect.Exception.Unsafe (unsafeThrow)

-- Naive constructor-context recursion: each runs in constant stack under pursc.
mapN :: (Int -> Int) -> List Int -> List Int
mapN _ Nil = Nil
mapN f (Cons x xs) = Cons (f x) (mapN f xs)

filterN :: (Int -> Boolean) -> List Int -> List Int
filterN _ Nil = Nil
filterN p (Cons x xs) = if p x then Cons x (filterN p xs) else filterN p xs

appendN :: List Int -> List Int -> List Int
appendN Nil ys = ys
appendN (Cons x xs) ys = Cons x (appendN xs ys)

zipN :: List Int -> List Int -> List Int
zipN (Cons x xs) (Cons y ys) = Cons (x * 10 + y) (zipN xs ys)
zipN _ _ = Nil

takeN :: Int -> List Int -> List Int
takeN n _ | n <= 0 = Nil
takeN _ Nil = Nil
takeN n (Cons x xs) = Cons x (takeN (n - 1) xs)

data Tree = Leaf | Node Tree Int Tree

-- Two self calls: not transformed, still correct.
mirror :: Tree -> Tree
mirror Leaf = Leaf
mirror (Node l x r) = Node (mirror r) x (mirror l)

build :: Int -> Tree
build 0 = Leaf
build n = Node (build (n - 1)) n (build (n - 1))

sumT :: Tree -> Int
sumT Leaf = 0
sumT (Node l x r) = sumT l * 3 + x + sumT r

-- A self call in a constructor that is not a list cell, and a Maybe result.
data Chain = End | Link Int Chain

chain :: Int -> Chain
chain 0 = End
chain n = Link n (chain (n - 1))

lenC :: Int -> Chain -> Int
lenC acc End = acc
lenC acc (Link _ c) = lenC (acc + 1) c

lastN :: List Int -> Maybe Int
lastN Nil = Nothing
lastN (Cons x Nil) = Just x
lastN (Cons _ xs) = lastN xs

total :: List Int -> Int
total = foldl (\a x -> (a + x) `mod` 1000000007) 0

main :: Effect Unit
main = do
  let n = 100000
  let xs = range 1 n
  log (show (total (mapN (_ * 3) xs)))
  log (show (total (filterN (\x -> x `mod` 7 == 0) xs)))
  log (show (total (appendN xs (mapN (_ + 1) xs))))
  log (show (total (zipN xs (range 5 (n + 7)))))
  log (show (total (takeN 12345 xs)))
  log (show (total (takeN 5 Nil)))
  log (show (sumT (mirror (build 12))))
  log (show (lenC 0 (chain n)))
  log (show (lastN (mapN (_ - 1) xs)))
  log (show (total (mapN (_ + 1) Nil)))
  -- The same on lists nothing else holds, so each cell is reused in place.
  log (show (total (mapN (_ * 3) (range 1 n))))
  log (show (total (filterN (\x -> x `mod` 7 == 0) (range 1 n))))
  log (show (total (appendN (range 1 n) (mapN (_ + 1) (range 1 n)))))
  log (show (total (zipN (range 1 n) (range 5 (n + 7)))))
  log (show (total (takeN 12345 (range 1 n))))
  log (show (mapN (_ + 1) (range 1 5)))
  -- A throw halfway through a transformed map releases the cells built so far.
  r <- try (pure unit >>= \_ -> pure (total (mapN (\x -> if x == 5000 then unsafeThrow "boom" else x) xs)))
  log (either message show r)
  r2 <- try (pure unit >>= \_ -> pure (total (filterN (\x -> x < 70000 || unsafeThrow "late") xs)))
  log (either message show r2)
