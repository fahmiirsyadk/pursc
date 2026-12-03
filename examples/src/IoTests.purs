-- | `Pursc.IO`: files, directories, the standard streams and sockets, as `Aff`. Its output is the same on Node,
-- | which runs the same module over `node:fs` and `node:net` (Pursc/IO.js), and as a pursc binary.
module IoTests where

import Prelude

import Data.Either (Either(..))
import Effect (Effect)
import Effect.Aff (attempt, launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Pursc.IO as IO

main :: Effect Unit
main = launchAff_ do
  let base = "tmp/io-test"
  IO.createDirectoryRecursive base
  IO.writeFile (base <> "/a.txt") "hello\n"
  IO.appendFile (base <> "/a.txt") "world\n"
  text <- IO.readFile (base <> "/a.txt")
  IO.writeStdout ("read back: " <> text)
  present <- IO.exists (base <> "/a.txt")
  liftEffect (log ("a.txt exists: " <> show present))
  IO.writeFile (base <> "/b.txt") "b"
  names <- IO.listDirectory base
  liftEffect (log ("after two writes: " <> show names))
  IO.rename (base <> "/b.txt") (base <> "/c.txt")
  renamed <- IO.listDirectory base
  liftEffect (log ("after rename: " <> show renamed))
  IO.removeFile (base <> "/c.txt")
  gone <- IO.exists (base <> "/c.txt")
  liftEffect (log ("c.txt exists: " <> show gone))
  IO.createDirectory (base <> "/sub")
  nested <- IO.listDirectory base
  liftEffect (log ("after mkdir: " <> show nested))
  IO.removeDirectory (base <> "/sub")
  missing <- attempt (IO.readFile (base <> "/none.txt"))
  liftEffect $ case missing of
    Left _ -> log "reading a missing file failed"
    Right _ -> log "reading a missing file succeeded"
  IO.removeFile (base <> "/a.txt")
  empty <- IO.listDirectory base
  liftEffect (log ("at the end: " <> show empty))
  IO.writeStderr "on stderr\n"
  listener <- IO.listen 0
  port <- IO.listenerPort listener
  client <- IO.connect "127.0.0.1" port
  IO.send client "ping"
  server <- IO.accept listener
  fromClient <- IO.receive server 4
  IO.send server "pong"
  fromServer <- IO.receive client 4
  liftEffect (log ("server heard: " <> fromClient))
  liftEffect (log ("client heard: " <> fromServer))
  IO.closeSocket client
  IO.closeSocket server
  IO.closeListener listener
  stdin <- IO.readStdin
  liftEffect (log ("on stdin: " <> stdin))
