module RouteTests where

import Prelude

import Data.Foldable (for_)
import Data.Maybe (Maybe(..), fromMaybe)
import Effect (Effect)
import Effect.Aff (launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Pursc.HTTP (Request, Response)
import Pursc.HTTP.Middleware (bearerToken, defaultCors, findHeader, withAuth, withCors, withLogging, withResponseHeaders)
import Pursc.HTTP.Routes (Path, Route, get, int, lit, link, match, mount, post, queryParam, queryParams, root, segment, str, describe, (</>))

data Color = Red | Green

color :: forall r. Path (Color -> r) r
color = segment "color" parse print
  where
  parse = case _ of
    "red" -> Just Red
    "green" -> Just Green
    _ -> Nothing
  print = case _ of
    Red -> "red"
    Green -> "green"

userPost :: forall r. Path (Int -> String -> r) r
userPost = lit "users" </> int "id" </> lit "posts" </> str "slug"

paint :: forall r. Path (Color -> Int -> r) r
paint = lit "paint" </> color </> int "coats"

items :: Array (Route String)
items =
  [ get root "all items"
  , get (lit "items" </> int "n") \n -> "item " <> show n
  ]

app :: Array (Route String)
app =
  [ get root "home"
  , get userPost \id slug -> "user " <> show id <> " post " <> slug
  , post userPost \id _ -> "new post for " <> show id
  , get paint \c n -> (case c of
      Red -> "red"
      Green -> "green") <> " x" <> show n
  ]
    <> mount (lit "api" </> lit "v1") (map (map ("v1: " <> _)) items)

main :: Effect Unit
main = do
  log (link userPost 7 "hello")
  log (link paint Green 2)
  log (link (lit "api" </> lit "v1" </> lit "items" </> int "n") 3)
  for_ (describe app) log
  log (link userPost 7 "a b/ü?")
  log $ show (match app "GET" "/users/7/posts/a%20b%2F%C3%BC%3F")
  log $ show (match app "GET" "/users/7/posts/%E0%A4%A")
  log $ show (queryParams "a=1&b=x+y%26z&flag&=e&bad=%ZZ&&c=k=v&a=2")
  log $ show (queryParam "a" "a=1&a=2") <> " " <> show (queryParam "missing" "a=1")
  for_
    [ [ "GET", "/" ]
    , [ "GET", "/users/7/posts/abc" ]
    , [ "GET", "/users/7/posts/abc/" ]
    , [ "POST", "/users/7/posts/abc" ]
    , [ "DELETE", "/users/7/posts/abc" ]
    , [ "GET", "/users/x/posts/abc" ]
    , [ "GET", "/users/7/posts/abc/extra" ]
    , [ "GET", "/paint/red/3" ]
    , [ "GET", "/paint/blue/3" ]
    , [ "GET", "/api/v1" ]
    , [ "GET", "/api/v1/items/4" ]
    , [ "GET", "/api/v2/items/4" ]
    ]
    case _ of
      [ method, path ] -> log (method <> " " <> path <> " -> " <> fromMaybe "no match" (match app method path))
      _ -> pure unit

  let
    mkReq :: String -> String -> Array { name :: String, value :: String } -> Request
    mkReq method path headers = { method, path, query: "", headers, body: "" }

    okHandler :: Request -> _
    okHandler req = pure { status: 200, headers: [], body: "ok:" <> req.path }

    stack :: Request -> _
    stack =
      ( withLogging (\line -> log ("mw-log: " <> line))
          <<< withCors defaultCors
          <<< withResponseHeaders [ { name: "X-App", value: "pursc" } ]
          <<< withAuth (\tok -> pure (tok == "secret"))
      ) okHandler

    showRes :: Response -> String
    showRes r = show r.status <> " " <> r.body <> " cors=" <> fromMaybe "-" (findHeader "Access-Control-Allow-Origin" r.headers) <> " app=" <> fromMaybe "-" (findHeader "x-app" r.headers)

  launchAff_ do
    r1 <- stack (mkReq "OPTIONS" "/notes" [])
    liftEffect (log ("mw-opt: " <> showRes r1))
    r2 <- stack (mkReq "GET" "/notes" [])
    liftEffect (log ("mw-unauth: " <> showRes r2))
    r3 <- stack (mkReq "GET" "/notes" [ { name: "Authorization", value: "Bearer wrong" } ])
    liftEffect (log ("mw-bad: " <> showRes r3))
    r4 <- stack (mkReq "GET" "/notes" [ { name: "authorization", value: "bearer secret" } ])
    liftEffect (log ("mw-ok: " <> showRes r4))
    liftEffect (log ("token: " <> fromMaybe "-" (bearerToken (mkReq "GET" "/" [ { name: "AUTHORIZATION", value: "Bearer tok-123" } ]))))
