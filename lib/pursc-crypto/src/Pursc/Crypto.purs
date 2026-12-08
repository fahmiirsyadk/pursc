-- | Native cryptographic hashes, HMAC, constant-time equality, secure random bytes, and UUIDs (ring on pursc, node:crypto on Node.js).
module Pursc.Crypto
  ( sha256
  , sha512
  , hmacSha256
  , timingSafeEqual
  , randomBytesHex
  , randomUUID
  ) where

import Effect (Effect)

foreign import sha256 :: String -> String
foreign import sha512 :: String -> String
foreign import hmacSha256 :: String -> String -> String
foreign import timingSafeEqual :: String -> String -> Boolean
foreign import randomBytesHex :: Int -> Effect String
foreign import randomUUID :: Effect String
