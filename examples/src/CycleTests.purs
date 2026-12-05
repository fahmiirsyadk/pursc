module CycleTests where

import Prelude

import Control.Lazy (fix)
import Data.Either (either)
import Data.Foldable (sum)
import Data.Lazy (defer, force)
import Data.List.Lazy as L
import Effect (Effect, forE)
import Effect.Aff (Aff, runAff_)
import Effect.Console (log)
import Effect.Ref as Ref
import Effect.Ref (Ref)

iterations :: Int
iterations = 100000

-- Lazy lists built by `fix` in Data.List.Lazy: each thunk captures the Lazy that holds it.
lists :: Int -> Int
lists i = L.length (L.take 3 (L.iterate (_ + 1) i)) + sum (L.take 2 (L.repeat i)) + sum (L.take 3 (L.cycle (L.cons i (L.cons (i + 1) L.nil))))

-- `fix` over Data.Lazy: the thunk captures the Lazy it is stored in.
lazyFix :: Int -> Int
lazyFix i = force (fix \_ -> defer \_ -> i * 2 + 1)

data Knot = Knot Int (Ref Knot)

-- A reference that holds a value which points back at the reference.
knot :: Int -> Effect Int
knot i = do
  r <- Ref.newWithSelf \self -> Knot i self
  Knot v _ <- Ref.read r
  pure v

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
    Ref.modify_ (\x -> (x + lists n + lazyFix n + k + a) `mod` 1000003) acc
  Ref.read acc >>= show >>> log
