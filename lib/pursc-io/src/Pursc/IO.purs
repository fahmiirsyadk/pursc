-- | A small IO surface that is not shaped like Node's: files, directories, the three standard streams and TCP
-- | sockets, each an `Aff` that fails through `Aff`'s error channel. The implementation is in the external library
-- | (`pursrt-ext`), so a program that imports this module and never calls it links nothing.
module Pursc.IO
  ( Socket
  , Listener
  , readFile
  , writeFile
  , appendFile
  , listDirectory
  , createDirectory
  , createDirectoryRecursive
  , removeFile
  , removeDirectory
  , rename
  , exists
  , writeStdout
  , writeStderr
  , readStdin
  , connect
  , send
  , receive
  , closeSocket
  , listen
  , listenerPort
  , accept
  , closeListener
  ) where

import Prelude

import Data.Either (Either(..))
import Effect (Effect)
import Effect.Aff (Aff, effectCanceler, makeAff)
import Effect.Exception (error)

-- | A connected TCP socket.
foreign import data Socket :: Type

-- | A listening TCP socket.
foreign import data Listener :: Type

aff1 :: forall a x. (x -> (a -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)) -> x -> Aff a
aff1 f x = makeAff \k -> do
  cancel <- f x (k <<< Right) (k <<< Left <<< error)
  pure (effectCanceler cancel)

aff2 :: forall a x y. (x -> y -> (a -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)) -> x -> y -> Aff a
aff2 f x y = makeAff \k -> do
  cancel <- f x y (k <<< Right) (k <<< Left <<< error)
  pure (effectCanceler cancel)

foreign import readFileFx :: String -> (String -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import writeFileFx :: String -> String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import appendFileFx :: String -> String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import listDirectoryFx :: String -> (Array String -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import createDirectoryFx :: String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import createDirectoryRecursiveFx :: String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import removeFileFx :: String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import removeDirectoryFx :: String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import renameFx :: String -> String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import existsFx :: String -> (Boolean -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import writeStdoutFx :: String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import writeStderrFx :: String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import readStdinFx :: (String -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import connectFx :: String -> Int -> (Socket -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import sendFx :: Socket -> String -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import receiveFx :: Socket -> Int -> (String -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import closeSocketFx :: Socket -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import listenFx :: Int -> (Listener -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import listenerPortFx :: Listener -> (Int -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import acceptFx :: Listener -> (Socket -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)
foreign import closeListenerFx :: Listener -> (Unit -> Effect Unit) -> (String -> Effect Unit) -> Effect (Effect Unit)

-- | The whole contents of a file, as UTF-8 text.
readFile :: String -> Aff String
readFile = aff1 readFileFx

-- | Replaces a file with `text`, creating it if it is not there.
writeFile :: String -> String -> Aff Unit
writeFile = aff2 writeFileFx

-- | Adds `text` to the end of a file, creating it if it is not there.
appendFile :: String -> String -> Aff Unit
appendFile = aff2 appendFileFx

-- | The names in a directory, without `.` or `..`, in byte order.
listDirectory :: String -> Aff (Array String)
listDirectory = aff1 listDirectoryFx

-- | Creates a directory, which must not already exist.
createDirectory :: String -> Aff Unit
createDirectory = aff1 createDirectoryFx

-- | Creates a directory and any missing parents; an existing directory is not an error.
createDirectoryRecursive :: String -> Aff Unit
createDirectoryRecursive = aff1 createDirectoryRecursiveFx

removeFile :: String -> Aff Unit
removeFile = aff1 removeFileFx

-- | Removes an empty directory.
removeDirectory :: String -> Aff Unit
removeDirectory = aff1 removeDirectoryFx

rename :: String -> String -> Aff Unit
rename = aff2 renameFx

exists :: String -> Aff Boolean
exists = aff1 existsFx

writeStdout :: String -> Aff Unit
writeStdout = aff1 writeStdoutFx

writeStderr :: String -> Aff Unit
writeStderr = aff1 writeStderrFx

-- | Everything on standard input, until its end.
readStdin :: Aff String
readStdin = makeAff \k -> do
  cancel <- readStdinFx (k <<< Right) (k <<< Left <<< error)
  pure (effectCanceler cancel)

-- | Connects to `host`:`port`, which must be an address this machine can reach.
connect :: String -> Int -> Aff Socket
connect = aff2 connectFx

send :: Socket -> String -> Aff Unit
send = aff2 sendFx

-- | Up to `size` bytes, as UTF-8 text; fewer at the end of the stream.
receive :: Socket -> Int -> Aff String
receive = aff2 receiveFx

closeSocket :: Socket -> Aff Unit
closeSocket = aff1 closeSocketFx

-- | Listens on `port` on the loopback address; port 0 takes one the system picks, which `listenerPort` reports.
listen :: Int -> Aff Listener
listen = aff1 listenFx

listenerPort :: Listener -> Aff Int
listenerPort = aff1 listenerPortFx

-- | The next connection to arrive.
accept :: Listener -> Aff Socket
accept = aff1 acceptFx

closeListener :: Listener -> Aff Unit
closeListener = aff1 closeListenerFx
