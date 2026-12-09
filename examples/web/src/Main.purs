module Main where

import Prelude

import Effect (Effect)
import Effect.Console (log)
import Greeting (greeting)

main :: Effect Unit
main = log (greeting 0)
