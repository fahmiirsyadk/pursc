module AffTests where

import Prelude

import Data.Either (Either, either)
import Data.Time.Duration (Milliseconds(..))
import Effect (Effect)
import Effect.Aff (Aff, attempt, bracket, catchError, delay, effectCanceler, forkAff, joinFiber, killFiber, launchAff_, makeAff, throwError)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Effect.Exception (Error, error, message)

outcome :: forall a. Either Error a -> String
outcome = either (\e -> "error: " <> message e) (const "ok")

pureBindMap :: Aff Unit
pureBindMap = do
  x <- pure 20
  y <- (_ + 1) <$> pure x
  liftEffect (log ("pure/bind/map " <> show y))

delays :: Aff Unit
delays = do
  a <- forkAff (delay (Milliseconds 30.0) *> liftEffect (log "slow 30"))
  b <- forkAff (delay (Milliseconds 10.0) *> liftEffect (log "fast 10"))
  c <- forkAff (delay (Milliseconds 20.0) *> liftEffect (log "mid 20"))
  _ <- joinFiber a
  _ <- joinFiber b
  _ <- joinFiber c
  liftEffect (log "delays done")

catching :: Aff Unit
catching = do
  r <- attempt (throwError (error "boom"))
  liftEffect (log ("attempt " <> outcome r))
  catchError (throwError (error "again")) (\e -> liftEffect (log ("recovered " <> message e)))

brackets :: Aff Unit
brackets = do
  v <- bracket (liftEffect (log "acquire") *> pure 5) (\x -> liftEffect (log ("release " <> show x))) (\x -> pure (x * 2))
  liftEffect (log ("bracket result " <> show v))
  r <- attempt (bracket (pure 1) (\_ -> liftEffect (log "release after error")) (\_ -> throwError (error "inside")))
  liftEffect (log ("bracket " <> outcome r))

killing :: Aff Unit
killing = do
  f <- forkAff (makeAff \_ -> pure (effectCanceler (log "canceler ran")))
  killFiber (error "stop") f
  liftEffect (log "killed")
  r <- attempt (joinFiber f)
  liftEffect (log ("join after kill " <> outcome r))

joining :: Aff Unit
joining = do
  g <- forkAff (delay (Milliseconds 5.0) *> pure 42)
  v <- joinFiber g
  liftEffect (log ("joined " <> show v))
  h <- forkAff (throwError (error "child failed") :: Aff Int)
  r <- attempt (joinFiber h)
  liftEffect (log ("child " <> outcome r))

main :: Effect Unit
main = launchAff_ do
  pureBindMap
  delays
  catching
  brackets
  killing
  joining
