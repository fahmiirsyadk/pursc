module RBTree where

import Prelude hiding (max)
import Effect (Effect)
import Effect.Console (log)

data Color = R | B
data Tree = E | T Color Tree Int Tree

balance :: Color -> Tree -> Int -> Tree -> Tree
balance B (T R (T R a x b) y c) z d = T R (T B a x b) y (T B c z d)
balance B (T R a x (T R b y c)) z d = T R (T B a x b) y (T B c z d)
balance B a x (T R (T R b y c) z d) = T R (T B a x b) y (T B c z d)
balance B a x (T R b y (T R c z d)) = T R (T B a x b) y (T B c z d)
balance color a x b = T color a x b

ins :: Int -> Tree -> Tree
ins x E = T R E x E
ins x (T color a y b) =
  if x < y then balance color (ins x a) y b
  else if x > y then balance color a y (ins x b)
  else T color a y b

insert :: Int -> Tree -> Tree
insert x s = case ins x s of
  T _ a y b -> T B a y b
  E -> E

build :: Int -> Tree -> Tree
build 0 acc = acc
build n acc = build (n - 1) (insert n acc)

count :: Tree -> Int
count E = 0
count (T _ a _ b) = 1 + count a + count b

main :: Effect Unit
main = log (show (count (build 1000000 E)))
