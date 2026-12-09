module UploadServer where

import Prelude

import Data.Either (Either, either)
import Data.Maybe (Maybe(..), maybe)
import Effect (Effect)
import Effect.Aff (Aff)
import Effect.Exception (Error, message)
import Node.Buffer.Immutable (ImmutableBuffer)
import Node.Buffer.Immutable as Buffer
import Node.Encoding (Encoding(..))
import Pursc.HTTP (BodyReader, Reply, readChunk, runAffFx, serveBody, text)

main :: Effect Unit
main = serveBody 8080 \req body r -> case req.path of
  "/count" -> runAffFx (answer r) (count body 0)
  "/echo" -> runAffFx (answer r) (Buffer.toString UTF8 <<< Buffer.concat <$> chunks body [])
  "/first" -> runAffFx (answer r) (maybe "empty" (\b -> "first " <> show (Buffer.size b)) <$> readChunk body)
  _ -> text r ("unread, body " <> show req.body)

count :: BodyReader -> Int -> Aff String
count body bytes = readChunk body >>= case _ of
  Just b -> count body (bytes + Buffer.size b)
  Nothing -> pure ("bytes " <> show bytes)

chunks :: BodyReader -> Array ImmutableBuffer -> Aff (Array ImmutableBuffer)
chunks body acc = readChunk body >>= case _ of
  Just b -> chunks body (acc <> [ b ])
  Nothing -> pure acc

answer :: Reply -> Either Error String -> Effect Unit
answer r = text r <<< either message identity
