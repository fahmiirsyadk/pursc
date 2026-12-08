-- | Cryptographic digests, HMAC, constant-time comparison, Base64URL, AES-256-GCM AEAD, async scrypt password hashing, CSPRNG, and UUIDs (`ring`/`scrypt`/`uuid` on pursc, `node:crypto` on Node.js).
module Pursc.Crypto
  ( AesKey
  , aesKeyFromHex
  , sha256
  , sha512
  , hmacSha256
  , timingSafeEqual
  , base64UrlEncode
  , base64UrlDecode
  , encryptAesGcm
  , decryptAesGcm
  , hashPassword
  , verifyPassword
  , randomBytesHex
  , randomUUID
  ) where

import Prelude

import Data.Either (Either(..))
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Aff (Aff, effectCanceler, error, makeAff)

foreign import data AesKey :: Type

type AsyncCb a = (a -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)

affCall :: forall a. AsyncCb a -> Aff a
affCall fx = makeAff \k -> effectCanceler <$> fx (k <<< Right) (k <<< Left <<< error)

foreign import sha256 :: String -> String
foreign import sha512 :: String -> String
foreign import hmacSha256 :: String -> String -> String
foreign import timingSafeEqual :: String -> String -> Boolean
foreign import base64UrlEncode :: String -> String
foreign import base64UrlDecodeImpl :: (String -> Maybe String) -> Maybe String -> String -> Maybe String
foreign import aesKeyFromHexImpl :: (AesKey -> Maybe AesKey) -> Maybe AesKey -> String -> Maybe AesKey
foreign import encryptAesGcm :: AesKey -> String -> Effect String
foreign import decryptAesGcmImpl :: (String -> Maybe String) -> Maybe String -> AesKey -> String -> Maybe String
foreign import hashPasswordFx :: String -> AsyncCb String
foreign import verifyPasswordFx :: String -> String -> AsyncCb Boolean
foreign import randomBytesHex :: Int -> Effect String
foreign import randomUUID :: Effect String

aesKeyFromHex :: String -> Maybe AesKey
aesKeyFromHex = aesKeyFromHexImpl Just Nothing

base64UrlDecode :: String -> Maybe String
base64UrlDecode = base64UrlDecodeImpl Just Nothing

decryptAesGcm :: AesKey -> String -> Maybe String
decryptAesGcm = decryptAesGcmImpl Just Nothing

hashPassword :: String -> Aff String
hashPassword = affCall <<< hashPasswordFx

verifyPassword :: String -> String -> Aff Boolean
verifyPassword pw = affCall <<< verifyPasswordFx pw
