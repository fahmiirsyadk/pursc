module ParTests where

import Prelude

import Control.Alt ((<|>))
import Control.Parallel (parTraverse_, parallel, sequential)
import Data.Either (Either, either)
import Data.Traversable (sequence)
import Data.Time.Duration (Milliseconds(..))
import Effect (Effect)
import Effect.Aff (Aff, delay, error, forkAff, generalBracket, killFiber, launchAff_, supervise, throwError, try)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Effect.Exception (Error, message)

outcome :: forall a. Either Error a -> String
outcome = either (\e -> "error: " <> message e) (const "ok")

note :: String -> Aff Unit
note s = liftEffect (log s)

-- A task that logs when it is cancelled and again when it finishes, so that a lost race is visible.
guarded :: String -> Number -> String -> Aff String
guarded name ms result = generalBracket
  (pure unit)
  { killed: \_ _ -> note ("cancel " <> name)
  , failed: \_ _ -> note ("fail " <> name)
  , completed: \_ _ -> pure unit
  }
  ( \_ -> do
      delay (Milliseconds ms)
      note ("done " <> name)
      pure result
  )

applyPar :: Aff Unit
applyPar = do
  r <- sequential ((\a b -> a <> b) <$> parallel (guarded "a" 20.0 "A") <*> parallel (guarded "b" 5.0 "B"))
  note ("apply " <> r)

traversePar :: Aff Unit
traversePar = do
  r <- sequential (sequence (map (\ms -> parallel (guarded ("x" <> show ms) ms (show ms))) [30.0, 10.0, 20.0]))
  note ("traverse " <> show r)

traverseParVoid :: Aff Unit
traverseParVoid = parTraverse_ (\ms -> guarded "v" ms "V") [20.0, 5.0]

raceSlowLoses :: Aff Unit
raceSlowLoses = do
  r <- sequential (parallel (guarded "slow" 50.0 "SLOW") <|> parallel (guarded "fast" 5.0 "FAST"))
  note ("race " <> r)

raceImmediateWins :: Aff Unit
raceImmediateWins = do
  r <- sequential (parallel (pure "now") <|> parallel (guarded "never" 50.0 "NEVER"))
  note ("race immediate " <> r)

raceBothFail :: Aff Unit
raceBothFail = do
  r <- try (sequential (parallel (guarded "fail-fast" 5.0 "x" *> throwError (error "early")) <|> parallel (guarded "fail-slow" 40.0 "y" *> throwError (error "late"))))
  note ("race both fail " <> outcome r)

supervisedCleanup :: Aff Unit
supervisedCleanup = do
  r <- supervise do
    _ <- forkAff (guarded "child1" 50.0 "one")
    _ <- forkAff (guarded "child2" 50.0 "two")
    delay (Milliseconds 5.0)
    pure "parent"
  note ("supervise " <> r)

supervisedChildDone :: Aff Unit
supervisedChildDone = do
  r <- supervise do
    _ <- forkAff (guarded "quick" 1.0 "quick")
    delay (Milliseconds 30.0)
    pure "parent"
  note ("supervise completed child " <> r)

supervisedKillChild :: Aff Unit
supervisedKillChild = do
  r <- supervise do
    f <- forkAff (guarded "killed" 50.0 "killed")
    delay (Milliseconds 5.0)
    _ <- killFiber (error "stop") f
    pure "parent"
  note ("supervise kill child " <> r)

supervisedNested :: Aff Unit
supervisedNested = do
  r <- supervise do
    _ <- forkAff (supervise (guarded "inner" 50.0 "inner"))
    delay (Milliseconds 5.0)
    pure "outer"
  note ("supervise nested " <> r)

main :: Effect Unit
main = launchAff_ do
  applyPar
  traversePar
  traverseParVoid
  raceSlowLoses
  raceImmediateWins
  raceBothFail
  supervisedCleanup
  supervisedChildDone
  supervisedKillChild
  supervisedNested
  note "par tests done"
