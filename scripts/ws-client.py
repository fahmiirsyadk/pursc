"""A minimal WebSocket client for stream-test.sh: opens ws://127.0.0.1:8080/ws, prints the first message, then sends
each argument and prints the reply as (opcode, payload). Python's standard library has no WebSocket client."""
import base64, os, socket, struct, sys


def frame(text, op=1):
    p = text.encode(); m = os.urandom(4)
    h = bytes([0x80 | op]) + (bytes([0x80 | len(p)]) if len(p) < 126 else bytes([0xFE]) + struct.pack(">H", len(p)))
    return h + m + bytes(b ^ m[i % 4] for i, b in enumerate(p))
def read(s):
    h = s.recv(2, socket.MSG_WAITALL); n = h[1] & 0x7F
    if n == 126: n = struct.unpack(">H", s.recv(2, socket.MSG_WAITALL))[0]
    return h[0] & 0x0F, s.recv(n, socket.MSG_WAITALL) if n else b""
s = socket.create_connection(("127.0.0.1", 8080)); s.settimeout(5)
key = base64.b64encode(os.urandom(16)).decode()
s.sendall(f"GET /ws HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
resp = b""
while b"\r\n\r\n" not in resp: resp += s.recv(1)
print(resp.split(b"\r\n")[0].decode())
print(read(s))
for t in sys.argv[1:]:
    s.sendall(frame(t)); print(read(s))
