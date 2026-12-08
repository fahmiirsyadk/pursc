-- | HS256 JSON Web Tokens (RFC 7519), signed and checked with `Pursc.Crypto`'s HMAC-SHA256.
-- |
-- | ```purescript
-- | token = sign secret (fromObject (Object.fromFoldable [ Tuple "sub" (fromString "42"), Tuple "exp" (fromNumber 1767225600.0) ]))
-- | verify secret now token -- Right claims, with now in Unix seconds (Effect.Now)
-- | ```
module Pursc.Crypto.JWT
  ( JwtError(..)
  , sign
  , verify
  ) where

import Prelude

import Data.Argonaut.Core (Json, stringify, toNumber, toObject, toString)
import Data.Argonaut.Parser (jsonParser)
import Data.Array as Array
import Data.Either (Either(..), hush, note)
import Data.Foldable (foldMap, traverse_)
import Data.Int (fromStringAs, hexadecimal)
import Data.Maybe (Maybe(..), fromMaybe, maybe)
import Data.String (Pattern(..), split)
import Data.String.CodeUnits as CU
import Foreign.Object (Object)
import Foreign.Object as Object
import Pursc.Crypto (base64UrlDecode, base64UrlEncode, hmacSha256, timingSafeEqual)

data JwtError = Malformed | BadSignature | Expired | NotYetValid

derive instance Eq JwtError

instance Show JwtError where
  show = case _ of
    Malformed -> "Malformed"
    BadSignature -> "BadSignature"
    Expired -> "Expired"
    NotYetValid -> "NotYetValid"

-- | A token carrying `claims`, a JSON object such as `{"sub":"42","exp":1767225600}`.
sign :: String -> Json -> String
sign secret claims = input <> "." <> signature secret input
  where
  input = base64UrlEncode """{"alg":"HS256","typ":"JWT"}""" <> "." <> base64UrlEncode (stringify claims)

-- | The claims of a token signed with `secret` whose `exp` is after `now` (Unix seconds) and whose `nbf` and
-- | `iat` are not, each when present. The signature is compared in constant time before anything is parsed.
verify :: String -> Number -> String -> Either JwtError (Object Json)
verify secret now token = case split (Pattern ".") token of
  [ h, p, s ] -> do
    unless (timingSafeEqual s (signature secret (h <> "." <> p))) (Left BadSignature)
    header <- object h
    unless ((Object.lookup "alg" header >>= toString) == Just "HS256") (Left Malformed)
    claims <- object p
    let time name ok err = traverse_ (\j -> unless (maybe false ok (toNumber j)) (Left err)) (Object.lookup name claims)
    time "exp" (now < _) Expired
    time "nbf" (_ <= now) NotYetValid
    time "iat" (_ <= now) NotYetValid
    pure claims
  _ -> Left Malformed
  where
  object = note Malformed <<< (toObject <=< hush <<< jsonParser <=< base64UrlDecode)

signature :: String -> String -> String
signature secret = hexToBase64Url <<< hmacSha256 secret

-- | Hex digits as unpadded Base64URL, three digits (12 bits) to two characters.
hexToBase64Url :: String -> String
hexToBase64Url hex = foldMap chars (Array.range 0 ((n - 1) / 3))
  where
  digits = Array.mapMaybe (fromStringAs hexadecimal <<< CU.singleton) (CU.toCharArray hex)
  n = Array.length digits
  at i = fromMaybe 0 (Array.index digits i)
  chars g =
    let
      v = at (3 * g) * 256 + at (3 * g + 1) * 16 + at (3 * g + 2)
    in
      char (v / 64) <> (if n - 3 * g > 1 then char (v `mod` 64) else "")
  char i = CU.slice i (i + 1) "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
