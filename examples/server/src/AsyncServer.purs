module AsyncServer where

import Prelude

import Data.Time.Duration (Milliseconds(..))
import Control.Monad.Error.Class (throwError)
import Effect (Effect)
import Effect.Aff (Aff, delay, forkAff, joinFiber)
import Effect.Exception (error)
import Effect.Exception.Unsafe (unsafeThrow)
import Pursc.HTTP (Request, Response, fetchText, serveAff)
import Server (body)

home :: String
home = "http://127.0.0.1:8080/"

route :: String -> Aff String
route "/sleep" = delay (Milliseconds 10.0) *> pure "slept"
route "/proxy" = fetchText home
route "/boom" = throwError (error "boom")
route "/par" = do
  a <- forkAff (fetchText home)
  b <- forkAff (fetchText home)
  x <- joinFiber a
  y <- joinFiber b
  pure (x <> y)
route path = pure (body path)

handle :: Request -> Aff Response
handle req =
  if req.path == "/syncboom" then unsafeThrow "sync boom"
  else do
    text <- route req.path
    pure { status: 200, headers: [ { name: "Content-Type", value: "text/plain" } ], body: text }

main :: Effect Unit
main = serveAff 8080 handle
