module NetTests where

import Prelude

import Effect (Effect)
import Effect.Console (log)
import Node.Buffer (toString)
import Node.Encoding (Encoding(..))
import Node.EventEmitter as EE
import Node.Net.Server as Server
import Node.Net.Socket as Socket
import Node.Stream as Stream

port :: Int
port = 47831

main :: Effect Unit
main = do
  server <- Server.createTcpServer
  void $ EE.on Server.connectionH
    ( \sock -> do
        let duplex = Socket.toDuplex sock
        void $ EE.on Stream.dataH (\buf -> void (Stream.write duplex buf)) duplex
        void $ EE.on Stream.endH (Stream.end duplex) duplex
    )
    server
  void $ EE.on Server.listeningH
    ( do
        client <- Socket.createConnectionTCP { port, host: "127.0.0.1" }
        let duplex = Socket.toDuplex client
        void $ EE.on Stream.dataH (\buf -> toString UTF8 buf >>= \text -> log ("client got " <> text) *> void (Stream.end duplex)) duplex
        void $ EE.on Stream.endH (log "client end") duplex
        void $ EE.on Stream.closeH (log "client close" *> Server.close server) duplex
        void $ EE.on Socket.connectH (void (Stream.writeString duplex UTF8 "ping")) client
    )
    server
  Server.listenTcp server { port, host: "127.0.0.1" }
