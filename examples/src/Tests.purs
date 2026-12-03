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

data Ls a = Emp | Ext a (Ls a)
data Pt = Pt Int Int
data Fns = Fns (Int -> Int)

toLs :: Int -> Int -> Ls Int
toLs a b = if a > b then Emp else Ext a (toLs (a + 1) b)

myMap :: forall a b. (a -> b) -> Ls a -> Ls b
myMap _ Emp = Emp
myMap f (Ext x xs) = Ext (f x) (myMap f xs)

myFoldr :: forall a b. (a -> b -> b) -> b -> Ls a -> b
myFoldr _ z Emp = z
myFoldr f z (Ext x xs) = f x (myFoldr f z xs)

myFilter :: forall a. (a -> Boolean) -> Ls a -> Ls a
myFilter _ Emp = Emp
myFilter p (Ext x xs) = if p x then Ext x (myFilter p xs) else myFilter p xs

lsSum :: Ls Int -> Int
lsSum xs = myFoldr (\x acc -> x + acc) 0 xs

comp :: forall a b c. (b -> c) -> (a -> b) -> a -> c
comp f g x = f (g x)

flip' :: forall a b c. (a -> b -> c) -> b -> a -> c
flip' f x y = f y x

konst :: forall a b. a -> b -> a
konst x _ = x

applyTwice :: forall a. (a -> a) -> a -> a
applyTwice f x = f (f x)

adder :: Int -> Int -> Int
adder a b = a + b

pick :: Int -> Int -> Int
pick n = if n > 0 then (\x -> x + n) else (\x -> x - n)

mapLin :: Int -> Int -> Ls Int -> Ls Int
mapLin a b xs = myMap (\y -> a * y + b) xs

ptVal :: Pt -> Int
ptVal (Pt a b) = a + b

ptSum :: Ls Pt -> Int
ptSum xs = myFoldr (\p acc -> ptVal p + acc) 0 xs

runFns :: Fns -> Int
runFns (Fns f) = f 10

mkSum :: Ls Int -> (Int -> Int)
mkSum xs = let f = \k -> k + lsSum xs in f

sumTo :: Int -> Int
sumTo n = go n 0
  where
  go k acc = if k == 0 then acc else go (k - 1) (acc + k)

scaledSum :: Int -> Ls Int -> Int
scaledSum n xs = lsSum (myMap f xs)
  where
  f x = x * n

class Named a where
  nameOf :: a -> Int

class Named a <= Describe a where
  describe :: a -> Int

class MyShow a where
  myShow :: a -> Int
  twice :: a -> Int

instance namedInt :: Named Int where
  nameOf x = x + 1

instance describeInt :: Describe Int where
  describe x = nameOf x * 2

instance myShowInt :: MyShow Int where
  myShow x = x * 10
  twice x = x + x

instance myShowLs :: MyShow a => MyShow (Ls a) where
  myShow Emp = 0
  myShow (Ext x xs) = myShow x + myShow xs
  twice xs = myShow xs * 2

showAll :: forall a. MyShow a => a -> Int
showAll x = myShow x + twice x

both :: forall a. Describe a => a -> Int
both x = nameOf x + describe x

mkPt :: Int -> Int -> { px :: Int, py :: Int }
mkPt a b = { px: a, py: b }

sumPt :: { px :: Int, py :: Int } -> Int
sumPt p = p.px + p.py

movePt :: Int -> { px :: Int, py :: Int } -> { px :: Int, py :: Int }
movePt d p = p { px = p.px + d }

prodPt :: { px :: Int, py :: Int } -> Int
prodPt { px, py } = px * py

nestedRec :: { inner :: { v :: Int }, tag :: Int }
nestedRec = { inner: { v: 3 }, tag: 1 }

ops :: { f :: Int -> Int, g :: Int -> Int -> Int }
ops = { f: \x -> x * 2, g: \a b -> a - b }

mkOps :: Int -> { f :: Int -> Int, g :: Int -> Int }
mkOps k = { f: \x -> x + k, g: \a -> a * k }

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
  log (show (lsSum (myMap (\x -> x * x) (toLs 1 10))))
  log (show (lsSum (myFilter (\x -> x `mod` 3 == 0) (toLs 1 10))))
  log (show (lsSum (mapLin 2 1 (toLs 1 4))))
  log (show (comp (\x -> x + 1) (\x -> x * 2) 5))
  log (show (flip' (\a b -> a - b) 1 10))
  log (show (konst 7 (ptVal (Pt 1 2))))
  let add3 = adder 3
  log (show (add3 10))
  log (show (pick 3 4 + pick (-2) 10))
  log (show (runFns (Fns (\x -> x * 3))))
  log (show (sumTo 10000))
  log (show (scaledSum 2 (toLs 1 3)))
  log (show (ptSum (myMap (Pt 7) (toLs 1 3))))
  log (show (mkSum (toLs 1 5) 1 + mkSum (toLs 1 5) 2))
  log (show (applyTwice (\x -> x * 10) 3))
  log (show (applyTwice (comp (adder 1) (adder 2)) 0))
  log (show (lsSum (myMap (flip' adder 100) (toLs 1 3))))
  log (show (sumPt (mkPt 3 4)))
  log (show (sumPt (movePt 10 (mkPt 3 4))))
  log (show (prodPt (mkPt 3 4)))
  log (show (nestedRec.inner.v + nestedRec.tag))
  log (show (ops.f 5 + ops.g 10 3))
  log (show ((mkOps 5).f 1 + (mkOps 2).g 3))
  log (show (sumPt (movePt 1 (movePt 2 (mkPt 0 0)))))
  log (show (showAll (3 :: Int)))
  log (show (showAll (toLs 1 3)))
  log (show (both (4 :: Int)))
  log (show (myShow (toLs 1 3) + twice (5 :: Int)))
  log (show (myShow (7 :: Int)))
  let g = ops.g
  log (show (g 9 1))
  let p0 = mkPt 1 2
  log (show (sumPt (movePt 5 p0) + sumPt p0))
