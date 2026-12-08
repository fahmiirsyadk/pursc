module StdlibTests where

import Prelude

import Data.Argonaut.Core (fromNumber, fromObject, fromString, stringify)
import Data.Array as Array
import Data.DateTime.Instant (unInstant)
import Data.Either (Either(..))
import Data.Foldable (for_)
import Data.Maybe (Maybe(..))
import Data.Newtype (unwrap)
import Data.String as String
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Aff (launchAff_, makeAff, nonCanceler)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Effect.Now (getTimezoneOffset, now)
import Effect.Random (random)
import Effect.Ref as Ref
import Node.Buffer as Buffer
import Node.ChildProcess as CP
import Node.ChildProcess.Aff as CPAff
import Node.Encoding (Encoding(..))
import Node.EventEmitter as EE
import Node.OS as OS
import Node.Stream as Stream
import Foreign.Object as Object
import Pursc.Crypto as Crypto
import Pursc.Crypto.JWT as JWT

main :: Effect Unit
main = do
  r1 <- random
  r2 <- random
  log $ "random bounds: " <> show (r1 >= 0.0 && r1 < 1.0 && r2 >= 0.0 && r2 < 1.0 && r1 /= r2)

  t1 <- now
  t2 <- now
  tz <- getTimezoneOffset
  let ms1 = unwrap (unInstant t1)
  let ms2 = unwrap (unInstant t2)
  log $ "now valid: " <> show (ms1 > 1700000000000.0 && ms2 >= ms1)
  log $ "tz offset: " <> show (unwrap tz)

  arch <- OS.arch
  endian <- OS.endianness
  home <- OS.homedir
  host <- OS.hostname
  mach <- OS.machine
  rel <- OS.release
  tmp <- OS.tmpdir
  typ <- OS.type_
  ver <- OS.version
  up <- OS.uptime
  la <- OS.loadavg

  log $ "eol len: " <> show (OS.eol == "\n")
  log $ "devNull: " <> OS.devNull
  log $ "arch: " <> show arch
  log $ "endian: " <> show endian
  log $ "home: " <> home
  log $ "host: " <> host
  log $ "machine: " <> mach
  log $ "release: " <> rel
  log $ "tmpdir: " <> tmp
  log $ "type: " <> typ
  log $ "version: " <> ver
  log $ "uptime > 0: " <> show (up > 0.0)
  log $ "loadavg valid: " <> show (la.one >= 0.0 && la.five >= 0.0 && la.fifteen >= 0.0)

  log $ "sha256: " <> Crypto.sha256 "abc"
  log $ "sha512: " <> Crypto.sha512 "abc"
  log $ "hmac: " <> Crypto.hmacSha256 "key" "The quick brown fox jumps over the lazy dog"
  log $ "ctEq: " <> show (Crypto.timingSafeEqual "secret" "secret") <> " " <> show (Crypto.timingSafeEqual "secret" "secrex")
  hx1 <- Crypto.randomBytesHex 16
  hx2 <- Crypto.randomBytesHex 16
  log $ "randHex: " <> show (String.length hx1 == 32 && hx1 /= hx2)
  u1 <- Crypto.randomUUID
  u2 <- Crypto.randomUUID
  log $ "uuid: " <> show (String.length u1 == 36 && u1 /= u2)

  outExec <- CP.execSync "printf 'hello shell'" >>= Buffer.toString UTF8
  log $ "execSync: " <> outExec
  outFile <- CP.execFileSync "/bin/echo" [ "-n", "hello file" ] >>= Buffer.toString UTF8
  log $ "execFileSync: " <> outFile
  inBuf <- Buffer.fromString "piped input" UTF8
  spRes <- CP.spawnSync' "/bin/cat" [] (_ { input = Just inBuf, cwd = Just "/tmp" })
  spOut <- Buffer.toString UTF8 spRes.stdout
  log $ "spawnSync: " <> spOut <> " / " <> show spRes.exitStatus

  let keyHex = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
  let b64 = Crypto.base64UrlEncode "hello+pursc/auth="
  log $ "b64url: " <> show (Crypto.base64UrlDecode b64 == Just "hello+pursc/auth=" && Crypto.base64UrlDecode "!!!" == Nothing && Crypto.base64UrlDecode "AB" == Nothing)
  aesOk <- case Crypto.aesKeyFromHex "short", Crypto.aesKeyFromHex keyHex of
    Nothing, Just key -> do
      tok <- Crypto.encryptAesGcm key "secret payload"
      pure (Crypto.decryptAesGcm key tok == Just "secret payload" && Crypto.decryptAesGcm key (tok <> "x") == Nothing)
    _, _ -> pure false
  log $ "aesGcm: " <> show aesOk
  let
    known = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
    tok = JWT.sign "k" (fromObject (Object.fromFoldable [ Tuple "sub" (fromString "42"), Tuple "nbf" (fromNumber 1000.0), Tuple "exp" (fromNumber 2000.0) ]))
    jwt secret at t = log $ "jwt: " <> show (stringify <<< fromObject <$> JWT.verify secret at t)
  log $ "jwt: " <> tok
  jwt "your-256-bit-secret" 1600000000.0 known
  jwt "wrong-secret" 1600000000.0 known
  jwt "your-256-bit-secret" 1500000000.0 known
  for_ [ 999.0, 1000.0, 1999.0, 2000.0 ] \t -> jwt "k" t tok
  jwt "k" 1500.0 (tok <> "x")
  jwt "k" 1500.0 "a.b"

  launchAff_ do
    phc <- Crypto.hashPassword "correct horse battery staple"
    okValid <- Crypto.verifyPassword "correct horse battery staple" phc
    okWrong <- Crypto.verifyPassword "wrong" phc
    okDosLn <- Crypto.verifyPassword "x" "$scrypt$ln=20,r=8,p=1$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"
    okDosR <- Crypto.verifyPassword "x" "$scrypt$ln=14,r=999,p=1$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"
    liftEffect $ log $ "scrypt: " <> show (okValid && not okWrong && not okDosLn && not okDosR)
    cp <- liftEffect $ CP.spawn "/bin/cat" []
    chunksRef <- liftEffect $ Ref.new []
    _ <- liftEffect $ EE.on Stream.dataH (\buf -> Ref.modify_ (\xs -> Array.snoc xs buf) chunksRef) (CP.stdout cp)
    spawned <- CPAff.waitSpawned cp
    pidOk <- pure $ case spawned of
      Right pid -> unwrap pid > 0
      Left _ -> false
    exit <- makeAff \done -> do
      _ <- EE.once CP.closeH (\st -> done (Right st)) cp
      _ <- Stream.writeString (CP.stdin cp) UTF8 "async-hello\n"
      Stream.end (CP.stdin cp)
      pure nonCanceler
    outStr <- liftEffect $ Ref.read chunksRef >>= Buffer.concat >>= Buffer.toString UTF8
    code <- liftEffect $ CP.exitCode cp
    liftEffect $ log $ "asyncSpawn: " <> outStr <> " / ok=" <> show pidOk <> " / exit=" <> show exit <> " / code=" <> show code
