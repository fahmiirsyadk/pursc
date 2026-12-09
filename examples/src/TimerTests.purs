module TimerTests where

import Prelude

import Data.Foldable (traverse_)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Console (log)
import Effect.Ref as Ref
import Effect.Timer (clearInterval, clearTimeout, setInterval, setTimeout)

main :: Effect Unit
main = do
  _ <- setTimeout 100 (log "timeout 100")
  _ <- setTimeout 10 (log "timeout 10")
  _ <- setTimeout 60 (log "timeout 60")
  _ <- setTimeout 150 (log "timeout 150")
  cancelled <- setTimeout 30 (log "never")
  clearTimeout cancelled
  _ <- setTimeout 25 do
    log "outer 25"
    _ <- setTimeout 0 (log "inner 0 after outer")
    pure unit
  ticks <- Ref.new 0
  self <- Ref.new Nothing
  iv <- setInterval 40 do
    n <- Ref.modify (_ + 1) ticks
    log ("interval " <> show n)
    if n == 3 then Ref.read self >>= traverse_ clearInterval else pure unit
  Ref.write (Just iv) self
  a <- setTimeout 1000 (log "never a")
  b <- setTimeout 1000 (log "never b")
  log ("distinct " <> show (a /= b))
  clearTimeout a
  clearTimeout b
  void $ setTimeout 200 do
    n <- Ref.read ticks
    log ("final ticks " <> show n)
    clearTimeout a
