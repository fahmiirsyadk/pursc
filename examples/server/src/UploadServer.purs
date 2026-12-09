module UploadServer where

import Prelude

import Data.Either (Either, either)
import Data.Foldable (foldl)
import Data.Maybe (Maybe(..), maybe)
import Effect (Effect)
import Effect.Aff (Aff)
import Effect.Exception (Error, message)
import Node.Buffer.Immutable (ImmutableBuffer)
import Node.Buffer.Immutable as Buffer
import Node.Encoding (Encoding(..))
import Pursc.HTTP (BodyReader, Reply, readChunk, runAffFx, serveBody, text)
import Pursc.HTTP.Multipart (Multipart, boundary, multipart, nextPart, partBody, readPart)

main :: Effect Unit
main = serveBody 8080 \req body r -> case req.path of
  "/count" -> runAffFx (answer r) (count body 0)
  "/echo" -> runAffFx (answer r) (Buffer.toString UTF8 <<< Buffer.concat <$> chunks body [])
  "/form" -> case boundary req of
    Just b -> multipart b body >>= \form -> runAffFx (answer r) (parts form)
    Nothing -> text r "not multipart"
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

-- | Each part as `name filename type size checksum`, a field's value in place of the last two.
parts :: Multipart -> Aff String
parts form = nextPart form >>= case _ of
  Nothing -> pure ""
  Just p -> do
    size <- case p.filename of
      Just _ -> partSize 0 0
      Nothing -> Buffer.toString UTF8 <$> partBody form
    rest <- parts form
    pure (p.name <> " " <> maybe "-" identity p.filename <> " " <> p.contentType <> " " <> size <> "\n" <> rest)
  where
  partSize n sum = readPart form >>= case _ of
    Just c -> partSize (n + Buffer.size c) (foldl (\h x -> (h * 31 + x) `mod` 65521) sum (Buffer.toArray c))
    Nothing -> pure (show n <> " " <> show sum)

answer :: Reply -> Either Error String -> Effect Unit
answer r = text r <<< either message identity
