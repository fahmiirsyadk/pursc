-- | A URL, parsed into its parts.
-- |
-- | ```purescript
-- | case parse "https://example.com:8443/a?b=c" of
-- |   Just u -> log u.origin    -- "https://example.com:8443"
-- |   Nothing -> log "not a URL"
-- | ```
-- |
-- | The parts are the ones a WHATWG `URL` reports: `protocol` keeps its colon, `port` is empty when it is the
-- | scheme's default, `search` keeps its `?`, `hash` keeps its `#`, and `origin` is `"null"` for a scheme that has
-- | none. `href` is the URL as written, normalized by the parser.
module Pursc.URL
  ( Url
  , parse
  , parseWith
  , parseRelative
  , canParse
  , render
  , portOf
  ) where

import Prelude

import Data.Int as Int
import Data.Maybe (Maybe(..))
import Data.Nullable (Nullable, toMaybe)

type Url =
  { href :: String
  , protocol :: String
  , username :: String
  , password :: String
  , host :: String
  , hostname :: String
  , port :: String
  , pathname :: String
  , search :: String
  , hash :: String
  , origin :: String
  }

-- | The record for `input`, resolved against `base` unless it is empty, or null when it is not a URL.
foreign import parseFx :: String -> String -> Nullable Url

-- | Parses an absolute URL.
parse :: String -> Maybe Url
parse = parseWith ""

-- | Parses `input`, resolved against `base` when it is relative to it.
parseWith :: String -> String -> Maybe Url
parseWith base input = toMaybe (parseFx input base)

-- | Parses a reference against a base URL, as a link on a page is resolved.
parseRelative :: Url -> String -> Maybe Url
parseRelative base reference = parseWith base.href reference

-- | Whether `input` parses as an absolute URL.
canParse :: String -> Boolean
canParse input = case parse input of
  Just _ -> true
  Nothing -> false

-- | The URL as written, normalized by the parser.
render :: Url -> String
render = _.href

-- | The port, when the URL names one: `Nothing` for a default port, which the parser leaves out.
portOf :: Url -> Maybe Int
portOf = Int.fromString <<< _.port
