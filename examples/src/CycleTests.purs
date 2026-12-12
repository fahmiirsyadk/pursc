module CycleTests where

import Prelude

import Control.Lazy (fix)
import Control.Monad.ST as ST
import Data.Array.ST as STA
import Data.Array.ST (STArray)
import Data.Either (either)
import Data.Foldable (sum)
import Data.Array as A
import Data.Lazy (Lazy, defer, force)
import Data.List.Lazy as L
import Effect (Effect, forE)
import Effect.Aff (Aff, runAff_)
import Effect.Console (log)
import Effect.Ref as Ref
import Effect.Ref (Ref)
import Foreign.Object.ST as STO
import Foreign.Object.ST (STObject)

iterations :: Int
iterations = 100000

-- Lazy lists built by `fix` in Data.List.Lazy: each thunk captures the Lazy that holds it.
lists :: Int -> Int
lists i = L.length (L.take 3 (L.iterate (_ + 1) i)) + sum (L.take 2 (L.repeat i)) + sum (L.take 3 (L.cycle (L.cons i (L.cons (i + 1) L.nil))))

-- `fix` over Data.Lazy: the thunk captures the Lazy it is stored in.
lazyFix :: Int -> Int
lazyFix i = force (fix \_ -> defer \_ -> i * 2 + 1)

data P = P Int (Lazy P)

-- A cell whose Lazy field's value is the cell itself, so forcing it ties the cell and the Lazy together.
selfLazy :: Int -> P
selfLazy i = let p = P i (defer \_ -> p) in p

forceSelf :: P -> Int
forceSelf (P v l) = case force l of P w _ -> v + w

-- Self-referencing Lazies and cyclic lazy lists that stay alive while more recursive values are built, so the
-- candidate buffer is purged between building them, forcing them and dropping them.
heldAcrossCollections :: Int -> Int
heldAcrossCollections n =
  let ps = A.range 1 n <#> selfLazy
      xss = A.range 1 n <#> \i -> L.cycle (L.cons i (L.cons 1 L.nil))
      first = sum (map forceSelf ps) + sum (map (\xs -> sum (L.take 5 xs)) xss)
      more = sum (map forceSelf (A.range 1 n <#> selfLazy))
  in (first + more + sum (map forceSelf ps) + sum (map (\xs -> sum (L.take 7 xs)) xss)) `mod` 1000003

data Knot = Knot Int (Ref Knot)

-- A reference that holds a value which points back at the reference.
knot :: Int -> Effect Int
knot i = do
  r <- Ref.newWithSelf \self -> Knot i self
  Knot v _ <- Ref.read r
  pure v

newtype Cell h = Cell (STArray h (Cell h))

-- An ST array that holds an element pointing back at the array, by push and by poke.
arrayKnot :: Int -> Int
arrayKnot i = ST.run do
  arr <- STA.new
  _ <- STA.push (Cell arr) arr
  _ <- STA.poke 0 (Cell arr) arr
  n <- STA.length arr
  pure (i + n)

newtype Slot h = Slot (STObject h (Slot h))

-- An ST object that holds a value pointing back at the object.
objectKnot :: Int -> Int
objectKnot i = ST.run do
  o <- STO.new
  _ <- STO.poke "self" (Slot o) o
  pure (i + 1)

-- `fix` over functions in Aff, run to completion without waiting for anything.
affFix :: Int -> Aff Int
affFix n = fix (\go k -> if k <= 0 then pure 0 else (_ + 1) <$> go (k - 1)) n

affRound :: Int -> Effect Int
affRound i = do
  out <- Ref.new 0
  _ <- runAff_ (either (const (pure unit)) (\v -> Ref.write v out)) (affFix (i `mod` 4))
  Ref.read out

main :: Effect Unit
main = do
  acc <- Ref.new 0
  forE 0 iterations \j -> do
    let n = iterations - j
    k <- knot n
    a <- affRound n
    Ref.modify_ (\x -> (x + lists n + lazyFix n + k + a + arrayKnot n + objectKnot n) `mod` 1000003) acc
  Ref.read acc >>= show >>> log
  log (show (heldAcrossCollections 20000))
