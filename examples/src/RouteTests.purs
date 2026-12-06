module RouteTests where

import Prelude

import Data.Foldable (for_)
import Data.Maybe (Maybe(..), fromMaybe)
import Effect (Effect)
import Effect.Console (log)
import Pursc.HTTP.Routes (Path, Route, get, int, lit, link, match, mount, post, root, segment, str, describe, (</>))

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
