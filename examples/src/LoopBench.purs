module LoopBench where

-- | The Effect and ST loop functions, each in a tight loop: `forE`, `whileE`, `untilE` and `foreachE`, and
-- | `ST.for` and `ST.foreach` filling and summing an `STArray`. scripts/loop-bench.sh times each kernel on its own
-- | (the kernel's name is the last argument; no argument runs them all) and counts the cells a `--checked` build
-- | allocates. It is the baseline for compiling these loops into native loops.

import Prelude

import Control.Monad.ST as ST
import Control.Monad.ST.Ref as STRef
import Data.Array as A
import Data.Array.ST as STA
import Data.Maybe (Maybe(..))
import Effect (Effect, forE, foreachE, untilE, whileE)
import Effect.Console (log)
import Effect.Ref as Ref
import Node.Process (argv)

iterations :: Int
iterations = 20000000

elements :: Int
elements = 5000000

modulus :: Int
modulus = 1000003

forSum :: Effect Int
forSum = do
  total <- Ref.new 0
  forE 0 iterations \i -> Ref.modify_ (\t -> (t + i) `mod` modulus) total
  Ref.read total

whileSum :: Effect Int
whileSum = do
  index <- Ref.new 0
  total <- Ref.new 0
  whileE ((_ < iterations) <$> Ref.read index) do
    i <- Ref.read index
    Ref.modify_ (\t -> (t + i * 3) `mod` modulus) total
    Ref.write (i + 1) index
  Ref.read total

untilCount :: Effect Int
untilCount = do
  index <- Ref.new 0
  untilE do
    i <- Ref.modify (_ + 1) index
    pure (i >= iterations)
  Ref.read index

foreachSum :: Effect Int
foreachSum = do
  let xs = A.range 1 elements
  total <- Ref.new 0
  foreachE xs \x -> Ref.modify_ (\t -> (t + x) `mod` modulus) total
  Ref.read total

stSum :: Int
stSum = ST.run do
  array <- STA.new
  ST.for 0 elements \i -> void (STA.push ((i * 7) `mod` 1009) array)
  xs <- STA.unsafeFreeze array
  total <- STRef.new 0
  ST.foreach xs \x -> void (STRef.modify (\t -> (t + x) `mod` modulus) total)
  STRef.read total

kernels :: Array String
kernels = [ "for", "while", "until", "foreach", "st" ]

kernel :: String -> Effect Unit
kernel = case _ of
  "for" -> forSum >>= report "forE"
  "while" -> whileSum >>= report "whileE"
  "until" -> untilCount >>= report "untilE"
  "foreach" -> foreachSum >>= report "foreachE"
  _ -> report "ST.for and ST.foreach" stSum
  where
  report label value = log (label <> ": " <> show value)

main :: Effect Unit
main = do
  args <- argv
  case A.last args of
    Just name | A.elem name kernels -> kernel name
    _ -> foreachE kernels kernel
