module RBTreeCk where

import Prelude
import Data.List (List(..))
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

rootVal :: Tree -> Int
rootVal E = 0
rootVal (T _ _ v _) = v

sumRoots :: List Tree -> Int -> Int
sumRoots Nil acc = acc
sumRoots (Cons t ts) acc = sumRoots ts (acc + rootVal t)

count :: Tree -> Int
count E = 0
count (T _ a _ b) = 1 + count a + count b

build :: Int -> Tree -> List Tree -> Int
build 0 acc saved = count acc + sumRoots saved 0
build n acc saved =
  let acc' = insert n acc
      saved' = if n `mod` 500 == 0 then Cons acc' saved else saved
  in build (n - 1) acc' saved'

main :: Effect Unit
main = log (show (build 500000 E Nil))
