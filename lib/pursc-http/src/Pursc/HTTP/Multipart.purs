-- | `multipart/form-data` bodies, read part by part from a `serveBody` request, each part's data chunk by chunk:
-- |
-- | ```purescript
-- | main = serveBody 8080 \req body r -> case boundary req of
-- |   Nothing -> text r "not a form"
-- |   Just b -> do
-- |     form <- multipart b body
-- |     runAffFx (either (const (text r "bad form")) (text r)) (names form)
-- |
-- | names form = nextPart form >>= case _ of
-- |   Just part -> (\rest -> part.name <> " " <> rest) <$> names form
-- |   Nothing -> pure ""
-- | ```
-- |
-- | Only the bytes that might begin a boundary are held back, so a file part streams at the client's pace however
-- | large it is.
module Pursc.HTTP.Multipart
  ( Multipart
  , Part
  , boundary
  , multipart
  , nextPart
  , readPart
  , partBody
  , indexOf
  ) where

import Prelude

import Data.Array (find, mapMaybe)
import Data.Array as Array
import Data.Maybe (Maybe(..), fromMaybe)
import Data.String (Pattern(..), split, stripPrefix, stripSuffix, toLower, trim)
import Data.String as String
import Effect (Effect)
import Effect.Aff (Aff, throwError)
import Effect.Class (liftEffect)
import Effect.Exception (error)
import Effect.Ref (Ref)
import Effect.Ref as Ref
import Node.Buffer.Immutable (ImmutableBuffer)
import Node.Buffer.Immutable as Buffer
import Node.Encoding (Encoding(..))
import Pursc.HTTP (BodyReader, Request, readChunk)
import Pursc.HTTP.Client (Header)

-- | One part's headers. `name` and `filename` come from its `Content-Disposition`, and `contentType` is
-- | `text/plain` when the part names none. Header names are lowercase.
type Part = { name :: String, filename :: Maybe String, contentType :: String, headers :: Array Header }

data Phase = Between | InBody | Done

-- | A multipart body being read. `buf` holds what was read but not handed out yet.
newtype Multipart = Multipart { reader :: BodyReader, delim :: ImmutableBuffer, state :: Ref { buf :: ImmutableBuffer, phase :: Phase } }

-- | Where `needle` first starts in a buffer at or after an offset, or -1.
foreign import indexOf :: ImmutableBuffer -> Int -> ImmutableBuffer -> Int

-- | The boundary of a `multipart/*` request, from its `Content-Type`.
boundary :: Request -> Maybe String
boundary req = do
  h <- find (\h -> toLower h.name == "content-type") req.headers
  case map trim (split (Pattern ";") h.value) of
    [] -> Nothing
    params -> do
      _ <- stripPrefix (Pattern "multipart/") (toLower (fromMaybe "" (Array.head params)))
      param "boundary" params

-- | Starts reading `body` as a multipart body with `boundary`.
multipart :: String -> BodyReader -> Effect Multipart
multipart b reader = do
  state <- Ref.new { buf: bytes "\r\n", phase: Between }
  pure (Multipart { reader, delim: bytes ("\r\n--" <> b), state })

-- | The next part's headers, or `Nothing` after the last. Any unread data of the current part is skipped.
nextPart :: Multipart -> Aff (Maybe Part)
nextPart mp@(Multipart m) = do
  s <- liftEffect (Ref.read m.state)
  case s.phase of
    Done -> pure Nothing
    InBody -> skip *> nextPart mp
    Between -> seek s.buf
  where
  skip = readPart mp >>= case _ of
    Just _ -> skip
    Nothing -> pure unit
  seek buf = do
    let i = indexOf m.delim 0 buf
    let after = i + Buffer.size m.delim
    if i < 0 then do
      set (Buffer.slice (max 0 (Buffer.size buf - Buffer.size m.delim + 1)) (Buffer.size buf) buf) Between
      pull mp "before its closing boundary" >>= seek
    else if Buffer.size buf < after + 2 then pull mp "in a boundary" >>= seek
    else case Buffer.toString UTF8 (Buffer.slice after (after + 2) buf) of
      "--" -> set (bytes "") Done $> Nothing
      "\r\n" -> headers (Buffer.slice after (Buffer.size buf) buf)
      _ -> throwError (error "multipart: a boundary is followed by neither CRLF nor --")
  headers buf = do
    let i = indexOf crlf2 0 buf
    if i >= 0 then do
      set (Buffer.slice (i + 4) (Buffer.size buf) buf) InBody
      pure (Just (part (Buffer.toString UTF8 (Buffer.slice 2 i buf))))
    else if Buffer.size buf > 16384 then throwError (error "multipart: a part's headers are over 16 KiB")
    else set buf Between *> pull mp "in a part's headers" >>= headers
  set buf phase = liftEffect (Ref.write { buf, phase } m.state)

-- | The current part's next chunk of data, or `Nothing` at its end.
readPart :: Multipart -> Aff (Maybe ImmutableBuffer)
readPart mp@(Multipart m) = do
  s <- liftEffect (Ref.read m.state)
  case s.phase of
    InBody -> do
      let i = indexOf m.delim 0 s.buf
      let safe = Buffer.size s.buf - Buffer.size m.delim + 1
      if i >= 0 then do
        set (Buffer.slice i (Buffer.size s.buf) s.buf) Between
        pure (if i > 0 then Just (Buffer.slice 0 i s.buf) else Nothing)
      else if safe > 0 then do
        set (Buffer.slice safe (Buffer.size s.buf) s.buf) InBody
        pure (Just (Buffer.slice 0 safe s.buf))
      else pull mp "inside a part" *> readPart mp
    _ -> pure Nothing
  where
  set buf phase = liftEffect (Ref.write { buf, phase } m.state)

-- | The rest of the current part's data in one buffer, for a field small enough to hold.
partBody :: Multipart -> Aff ImmutableBuffer
partBody mp = go []
  where
  go acc = readPart mp >>= case _ of
    Just c -> go (acc <> [ c ])
    Nothing -> pure (Buffer.concat acc)

-- | Appends the body's next chunk to the held bytes and returns them, or fails when the body ended `where`.
pull :: Multipart -> String -> Aff ImmutableBuffer
pull (Multipart m) where_ = readChunk m.reader >>= case _ of
  Nothing -> throwError (error ("multipart: the body ended " <> where_))
  Just c -> liftEffect do
    s <- Ref.read m.state
    let buf = Buffer.concat [ s.buf, c ]
    Ref.write (s { buf = buf }) m.state
    pure buf

part :: String -> Part
part text =
  { name: fromMaybe "" (param "name" disposition)
  , filename: param "filename" disposition
  , contentType: fromMaybe "text/plain" (_.value <$> find (\h -> h.name == "content-type") headers)
  , headers
  }
  where
  headers = mapMaybe header (split (Pattern "\r\n") text)
  disposition = map trim (split (Pattern ";") (fromMaybe "" (_.value <$> find (\h -> h.name == "content-disposition") headers)))
  header line = case String.indexOf (Pattern ":") line of
    Just i -> Just { name: toLower (trim (String.take i line)), value: trim (String.drop (i + 1) line) }
    Nothing -> Nothing

-- | `key`'s value among `key=value` parameters, without its quotes.
param :: String -> Array String -> Maybe String
param key params = unquote <$> Array.findMap (stripPrefix (Pattern (key <> "="))) params
  where
  unquote v = fromMaybe v (stripPrefix (Pattern "\"") v >>= stripSuffix (Pattern "\""))

bytes :: String -> ImmutableBuffer
bytes s = Buffer.fromString s UTF8

crlf2 :: ImmutableBuffer
crlf2 = bytes "\r\n\r\n"
