module Fib where

import Prelude

import Effect (Effect)
import Effect.Console (log)

fib :: Int -> Int
fib n = if n < 2 then n else fib (n - 1) + fib (n - 2)

main :: Effect Unit
main = log (show (fib 35))
