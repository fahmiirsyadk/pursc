-- | A command-line program's view of Node: `process.stdout` and `process.stderr` as streams, `process.stdin` read line
-- | by line through `readline` (with a question and a prompt written to stdout), a file written through a write stream,
-- | `nextTick` and the exit code. Run with two lines on stdin; its output is the same on Node and as a pursc binary.
module StdioTests where

import Prelude

import Data.Options ((:=))
import Effect (Effect)
import Effect.Console (log)
import Effect.Ref as Ref
import Node.Buffer as Buffer
import Node.Encoding (Encoding(..))
import Node.EventEmitter (on_)
import Node.FS.Stream as FS
import Node.FS.Sync as Sync
import Node.Process as Process
import Node.ReadLine as RL
import Node.Stream as Stream

main :: Effect Unit
main = do
  _ <- Stream.writeString Process.stdout UTF8 "to stdout\n"
  _ <- Stream.writeString Process.stderr UTF8 "to stderr\n"
  log ("stdin is a terminal: " <> show Process.stdinIsTTY)
  log ("stdout is a terminal: " <> show Process.stdoutIsTTY)
  Process.nextTick (log "next tick")
  log "before the tick"
  before <- Process.getExitCode
  Process.setExitCode 0
  after <- Process.getExitCode
  log ("exit code: " <> show before <> " then " <> show after)
  up <- Process.uptime
  log ("uptime is positive: " <> show (up > 0.0))
  rss <- Process.memoryUsageRss
  log ("resident memory is positive: " <> show (rss > 0))
  let path = "tmp/stdio-test.txt"
  w <- FS.createWriteStream path
  _ <- Stream.writeString w UTF8 "first\n"
  _ <- Stream.write w =<< bufferOf "second\n"
  w # on_ Stream.finishH do
    text <- Sync.readTextFile UTF8 path
    log ("written: " <> show text)
    Sync.unlink path
    readStdin
  Stream.end w
  where
  bufferOf s = do
    -- A Buffer through `Node.Buffer` keeps this module's imports to the packages the examples already use.
    Buffer.fromString s UTF8

readStdin :: Effect Unit
readStdin = do
  rl <- RL.createInterface Process.stdin (RL.output := Process.stdout)
  count <- Ref.new 0
  rl # RL.question "Your name? " \name -> do
    log ("hello, " <> name)
    RL.setPrompt "> " rl
    RL.prompt rl
  rl # on_ RL.lineH \l -> do
    Ref.modify_ (_ + 1) count
    log ("line: " <> l)
  rl # on_ RL.closeH do
    n <- Ref.read count
    log ("stdin closed after " <> show n <> " more line" <> (if n == 1 then "" else "s"))
