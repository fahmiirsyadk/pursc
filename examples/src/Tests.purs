module Tests where

import Prelude

import Effect (Effect)
import Effect.Console (log)

data L = Nil | Cons Int L
data Shape = Circle Int | Rect Int Int | Dot

range :: Int -> Int -> L
range a b = if a > b then Nil else Cons a (range (a + 1) b)

sum :: L -> Int
sum Nil = 0
sum (Cons x xs) = x + sum xs

len :: L -> Int -> Int
len Nil acc = acc
len (Cons _ xs) acc = len xs (acc + 1)

mapDouble :: L -> L
mapDouble Nil = Nil
mapDouble (Cons x xs) = Cons (x * 2) (mapDouble xs)

append :: L -> L -> L
append Nil ys = ys
append (Cons x xs) ys = Cons x (append xs ys)

filterEven :: L -> L
filterEven Nil = Nil
filterEven (Cons x xs)
  | x `mod` 2 == 0 = Cons x (filterEven xs)
  | otherwise = filterEven xs

area :: Shape -> Int
area (Circle r) = 3 * r * r
area (Rect w h) = w * h
area Dot = 0

classify :: Int -> Int
classify 0 = 100
classify 1 = 101
classify n = if n < 0 then negate n else n `div` 2

second :: L -> Int
second (Cons _ (Cons y _)) = y
second _ = -1

shared :: L -> Int
shared xs = sum xs + sum (mapDouble xs) + len xs 0

nested :: Int -> Int
nested n =
  let a = n * 3
      b = case a of
        9 -> 1
        _ -> 2
  in a + b

collatz :: Int -> Int -> Int
collatz 1 steps = steps
collatz n steps = collatz (if n `mod` 2 == 0 then n `div` 2 else 3 * n + 1) (steps + 1)

main :: Effect Unit
main = do
  log "pursc tests"
  log (show (sum (range 1 100)))
  log (show (len (range 1 100000) 0))
  log (show (sum (mapDouble (range 1 10))))
  log (show (sum (append (range 1 5) (range 6 10))))
  log (show (sum (filterEven (range 1 20))))
  log (show (area (Circle 2) + area (Rect 3 4) + area Dot))
  log (show (classify 0 + classify 1 + classify (-7) + classify 9))
  log (show (second (range 5 9)))
  log (show (second (range 5 5)))
  log (show (shared (range 1 10)))
  log (show (nested 3 + nested 4))
  log (show (collatz 27 0))
  log (show ((-7) `div` 2))
  log (show ((-7) `mod` 2))
  log (show (2147483647 + 1))
