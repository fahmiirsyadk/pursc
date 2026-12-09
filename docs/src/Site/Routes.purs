module Site.Routes
  ( Page(..)
  , routeOf
  , hrefOf
  , docSlug
  ) where

import Prelude

import Data.Array (head)
import Data.Maybe (Maybe(..))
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

-- | A link relative to the page's base, so the site works under any path prefix.
hrefOf :: Page -> String
hrefOf = append "." <<< case _ of
  Home -> link home
  Docs -> link docs
  DocPage slug -> link docPage slug

-- | The guide page a route shows: its own, or the first for the guide's index.
docSlug :: Array String -> Page -> Maybe String
docSlug slugs = case _ of
  DocPage slug -> Just slug
  Docs -> head slugs
  Home -> Nothing
