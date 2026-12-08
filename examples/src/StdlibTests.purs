module StdlibTests where

import Prelude

import Data.DateTime.Instant (unInstant)
import Data.Maybe (Maybe(..))
import Data.Newtype (unwrap)
import Data.String as String
import Effect (Effect)
import Effect.Console (log)
import Effect.Now (getTimezoneOffset, now)
import Effect.Random (random)
import Node.Buffer as Buffer
import Node.ChildProcess as CP
import Node.Encoding (Encoding(..))
import Node.OS as OS
import Pursc.Crypto as Crypto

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
