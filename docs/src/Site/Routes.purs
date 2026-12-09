module Site.Routes
  ( Page(..)
  , routeOf
  , hrefOf
  ) where

import Prelude

import Data.Maybe (Maybe)
import Pursc.HTTP.Path (Path, Route, get, link, lit, match, root, str, (</>))

data Page = Home | Docs | DocPage String

derive instance Eq Page

home :: forall r. Path r r
home = root

docs :: forall r. Path r r
docs = lit "docs"

docPage :: forall r. Path (String -> r) r
docPage = docs </> str "page"

routes :: Array (Route Page)
routes = [ get home Home, get docs Docs, get docPage DocPage ]

routeOf :: String -> Maybe Page
routeOf = match routes "GET"

hrefOf :: Page -> String
hrefOf Home = link home
hrefOf Docs = link docs
hrefOf (DocPage slug) = link docPage slug
