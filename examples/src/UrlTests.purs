module UrlTests where

import Prelude

import Data.Foldable (for_)
import Data.Maybe (Maybe(..))
import Data.String (joinWith)
import Effect (Effect)
import Effect.Console (log)
import Pursc.URL (Url, parse, parseRelative, portOf, render)

-- | Every part of a parsed URL on one line, so Node and pursrt can be compared byte for byte.
showUrl :: Url -> String
showUrl u = joinWith " | "
  [ u.href, u.protocol, u.username, u.password, u.host, u.hostname, u.port, u.pathname, u.search, u.hash, u.origin ]

absolute :: Array String
absolute =
  [ "https://example.com"
  , "https://example.com:8443/a/b?x=1&y=2#frag"
  , "HTTP://Example.COM:80/Path"
  , "http://user:pw@host.tld:8080/"
  , "http://[::1]:3000/x"
  , "https://münchen.de/straße"
  , "mailto:someone@example.com"
  , "file:///tmp/x.txt"
  , "ftp://ftp.example.com/pub"
  , "https://example.com/?q=a b"
  , "https://example.com/?#"
  , "foo://host"
  , "blob:https://example.com/id"
  , "http://1.2.3.4:80/"
  , "not a url"
  , "http://"
  ]

relative :: Array String
relative = [ "/a/b", "?q=1", "../up", "//other.tld/x", "x", "" ]

main :: Effect Unit
main = do
  for_ absolute \input -> case parse input of
    Just u -> log (input <> " -> " <> showUrl u <> " | render " <> render u <> " | port " <> show (portOf u))
    Nothing -> log (input <> " -> no URL")
  for_ relative \reference -> case parseRelative base reference of
    Just u -> log ("base " <> reference <> " -> " <> u.href <> " | " <> u.pathname <> " | " <> u.search)
    Nothing -> log ("base " <> reference <> " -> no URL")
  where
  base = case parse "https://example.com/dir/page?x=1#frag" of
    Just u -> u
    Nothing -> { href: "", protocol: "", username: "", password: "", host: "", hostname: "", port: "", pathname: "", search: "", hash: "", origin: "" }
