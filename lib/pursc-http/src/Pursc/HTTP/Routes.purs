-- | Routes as plain values. A `Path f r` matches request paths and builds links from the same definition: `f` is
-- | the handler's type, a function of the path's captures that gives an `r`.
-- |
-- | ```purescript
-- | userPost :: forall r. Path (Int -> String -> r) r
-- | userPost = lit "users" </> int "id" </> lit "posts" </> str "slug"
-- |
-- | app :: Array (Route Handler)
-- | app = [ get userPost \id slug req reply -> ... ]
-- |
-- | main = serveReply 8080 (dispatch app notFound)
-- | link userPost 1 "hi" -- "/users/1/posts/hi"
-- | ```
-- |
-- | Segments are matched percent-decoded and `link` percent-encodes them. `queryParam` and `queryParams` read
-- | a request's `query`.
module Pursc.HTTP.Routes
  ( Path
  , Route
  , Handler
  , root
  , lit
  , segment
  , int
  , str
  , compose
  , (</>)
  , route
  , get
  , post
  , put
  , delete
  , mount
  , match
  , dispatch
  , notFound
  , link
  , describePath
  , describe
  , queryParams
  , queryParam
  ) where

import Prelude hiding (compose)

import Data.Array as Array
import Data.Foldable (lookup)
import Data.Int as Int
import Data.Maybe (Maybe(..))
import Data.String (Pattern(..), Replacement(..), joinWith, replaceAll, split)
import Data.String.CodeUnits as CU
import Data.Traversable (traverse)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Pursc.HTTP (Reply, Request, percentDecode, percentEncode, reply)

newtype Path f r = Path
  { parse :: Array String -> f -> Maybe { rest :: Array String, value :: r }
  , print :: (Array String -> r) -> f
  , doc :: Array String
  }

-- | The empty path: `/` on its own, or nothing added to a prefix.
root :: forall r. Path r r
root = Path { parse: \rest value -> Just { rest, value }, print: \k -> k [], doc: [] }

-- | A fixed segment.
lit :: forall r. String -> Path r r
lit s = Path
  { parse: \segs h -> case Array.uncons segs of
      Just { head, tail } | head == s -> Just { rest: tail, value: h }
      _ -> Nothing
  , print: \k -> k [ s ]
  , doc: [ s ]
  }

-- | A captured segment, read with `parse` and written with `print`. `name` is only for `describe`.
segment :: forall a r. String -> (String -> Maybe a) -> (a -> String) -> Path (a -> r) r
segment name parse print = Path
  { parse: \segs h -> case Array.uncons segs of
      Just { head, tail } -> (\a -> { rest: tail, value: h a }) <$> parse head
      Nothing -> Nothing
  , print: \k a -> k [ print a ]
  , doc: [ ":" <> name ]
  }

int :: forall r. String -> Path (Int -> r) r
int name = segment name Int.fromString show

str :: forall r. String -> Path (String -> r) r
str name = segment name Just identity

compose :: forall f g r. Path f g -> Path g r -> Path f r
compose (Path a) (Path b) = Path
  { parse: \segs h -> a.parse segs h >>= \m -> b.parse m.rest m.value
  , print: \k -> a.print \s1 -> b.print \s2 -> k (s1 <> s2)
  , doc: a.doc <> b.doc
  }

infixr 6 compose as </>

type Handler = Request -> Reply -> Effect Unit

newtype Route a = Route { method :: String, doc :: Array String, run :: Array String -> Maybe a }

instance Functor Route where
  map f (Route r) = Route r { run = \segs -> f <$> r.run segs }

-- | A route for `method` requests whose whole path matches.
route :: forall f a. String -> Path f a -> f -> Route a
route method (Path p) h = Route
  { method
  , doc: p.doc
  , run: \segs -> case p.parse segs h of
      Just { rest: [], value } -> Just value
      _ -> Nothing
  }

get :: forall f a. Path f a -> f -> Route a
get = route "GET"

post :: forall f a. Path f a -> f -> Route a
post = route "POST"

put :: forall f a. Path f a -> f -> Route a
put = route "PUT"

delete :: forall f a. Path f a -> f -> Route a
delete = route "DELETE"

-- | Serves `routes` under a prefix.
mount :: forall a. (forall r. Path r r) -> Array (Route a) -> Array (Route a)
mount prefix = map \(Route r) -> Route r { doc = p.doc <> r.doc, run = \segs -> p.parse segs unit >>= \m -> r.run m.rest }
  where
  Path p = prefix

-- | The first route that matches a method and path.
match :: forall a. Array (Route a) -> String -> String -> Maybe a
match routes method path = traverse percentDecode (Array.filter (_ /= "") (split (Pattern "/") path)) >>= \segs ->
  Array.findMap (\(Route r) -> if r.method == method then r.run segs else Nothing) routes

-- | A handler that answers with the first matching route, else with `fallback`.
dispatch :: Array (Route Handler) -> Handler -> Handler
dispatch routes fallback req = case match routes req.method req.path of
  Just h -> h req
  Nothing -> fallback req

notFound :: Handler
notFound _ r = reply r { status: 404, headers: [ { name: "Content-Type", value: "text/plain" } ], body: "Not Found" }

link :: forall f. Path f String -> f
link (Path p) = p.print \segs -> "/" <> joinWith "/" (map percentEncode segs)

describePath :: forall f r. Path f r -> String
describePath (Path p) = "/" <> joinWith "/" p.doc

describe :: forall a. Array (Route a) -> Array String
describe = map \(Route r) -> r.method <> " /" <> joinWith "/" r.doc

-- | The `name=value` pairs of a query string, in order, with `+` read as a space and percent-decoded. A name
-- | without `=` has the value `""`, and a pair that does not decode is left out.
queryParams :: String -> Array (Tuple String String)
queryParams = Array.mapMaybe pair <<< Array.filter (_ /= "") <<< split (Pattern "&")
  where
  pair kv = case CU.indexOf (Pattern "=") kv of
    Just i -> let { before, after } = CU.splitAt i kv in Tuple <$> decode before <*> decode (CU.drop 1 after)
    Nothing -> Tuple <$> decode kv <*> Just ""
  decode = percentDecode <<< replaceAll (Pattern "+") (Replacement " ")

-- | The first value of `name` in a query string: `queryParam "page" req.query`.
queryParam :: String -> String -> Maybe String
queryParam name = lookup name <<< queryParams
