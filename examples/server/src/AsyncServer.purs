module AsyncServer where

import Prelude

import Control.Monad.Error.Class (throwError)
import Data.Time.Duration (Milliseconds(..))
import Effect (Effect)
import Effect.Aff (Aff, delay, forkAff, joinFiber)
import Effect.Exception (error)
import Effect.Exception.Unsafe (unsafeThrow)
import Pursc.HTTP (Request, Response, fetchText, serveAff)
import Server (body)

home :: String
home = "http://127.0.0.1:8080/"

route :: String -> Aff String
route "/sleep" = delay (Milliseconds 10.0) $> "slept"
route "/proxy" = fetchText home
route "/boom" = throwError (error "boom")
route "/par" = do
  a <- forkAff (fetchText home)
  b <- forkAff (fetchText home)
  (<>) <$> joinFiber a <*> joinFiber b
route path = pure (body path)

okResponse :: String -> Response
okResponse text =
  { status: 200
  , headers: [ { name: "Content-Type", value: "text/plain" } ]
  , body: text
  }

handle :: Request -> Aff Response
handle { path: "/syncboom" } = unsafeThrow "sync boom"
handle { path } = okResponse <$> route path

main :: Effect Unit
main = serveAff 8080 handle
