module EffBench where
import Prelude
import Control.Monad.Rec.Class (Step(..), tailRecM)
import Effect (Effect)
import Effect.Console (log)
import Effect.Ref as Ref
main :: Effect Unit
main = do
  r <- Ref.new 0
  n <- tailRecM (\k -> if k == 0 then pure (Done k) else do
          Ref.modify_ (_ + k) r
          pure (Loop (k - 1))) 3000000
  v <- Ref.read r
  log (show (n + v))
