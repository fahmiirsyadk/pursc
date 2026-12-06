"""Slow and stuck clients for stream-test.sh, against StreamServer on 127.0.0.1:8080 run with a small
PURSC_SEND_BUFFER and PURSC_MAX_BODY. Each mode prints one line for the script to compare:
  download  reads /download slowly through a small receive window and prints the body size, which must be the
            whole 16 MiB.
  flood     opens /flood, reads nothing for a while, then prints whether the body was cut off before its end.
  ws-download  reads /ws-download slowly and prints the messages received before the close, which must be 256.
  ws-flood  opens /ws-flood, reads nothing for a while, then prints whether the socket was dropped without a close.
  ws-big    sends /ws a message over PURSC_MAX_BODY and prints whether the server closed the socket."""
import base64, os, socket, struct, sys, time

def connect():
    s = socket.create_connection(("127.0.0.1", 8080)); s.settimeout(10)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 65536)
    return s

def head(s):
    resp = b""
    while b"\r\n\r\n" not in resp:
        b = s.recv(1)
        if not b: return None
        resp += b
    return resp

def rest(s):
    data = b""
    try:
        while (b := s.recv(65536)): data += b
    except (ConnectionResetError, socket.timeout):
        pass
    return data

def dechunk(data):
    body, i = b"", 0
    while True:
        j = data.index(b"\r\n", i); n = int(data[i:j], 16)
        if n == 0: return body
        body += data[j + 2:j + 2 + n]; i = j + 4 + n

def upgrade(s, path):
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall(f"GET {path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
    assert (head(s) or b"").startswith(b"HTTP/1.1 101")

def frames(data):
    """The opcodes of the complete frames in `data`, and whether a partial one follows."""
    ops, i = [], 0
    while i + 2 <= len(data):
        n, j = data[i + 1] & 0x7F, i + 2
        if n == 126: n, j = struct.unpack(">H", data[j:j + 2])[0], j + 2
        elif n == 127: n, j = struct.unpack(">Q", data[j:j + 8])[0], j + 8
        if j + n > len(data): break
        ops.append(data[i] & 0x0F); i = j + n
    return ops, i < len(data)

mode = sys.argv[1]
s = connect()
if mode == "download":
    s.sendall(b"GET /download HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"); head(s)
    data = bytearray()
    while (b := s.recv(65536)):
        data += b; time.sleep(0.005)
    try: print(len(dechunk(bytes(data))))
    except ValueError: print(f"cut off after {len(data)} bytes")
elif mode == "flood":
    s.sendall(b"GET /flood HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"); time.sleep(1)
    data = rest(s) if head(s) else b""
    print("cut off" if not data.endswith(b"0\r\n\r\n") and len(data) < 1024 * 65536 else f"whole: {len(data)}")
elif mode == "ws-download":
    upgrade(s, "/ws-download")
    data = bytearray()
    while (b := s.recv(65536)):
        data += b; time.sleep(0.005)
    ops, _ = frames(bytes(data))
    print(f"{ops.count(1)} messages, close={8 in ops}")
elif mode == "ws-flood":
    upgrade(s, "/ws-flood"); time.sleep(1)
    ops, _ = frames(rest(s))
    print("dropped" if 8 not in ops and len(ops) < 1024 else f"{len(ops)} messages, close={8 in ops}")
elif mode == "ws-big":
    upgrade(s, "/ws")
    p = b"x" * (2 * 1024 * 1024); m = os.urandom(4)
    frame = bytes([0x81, 0xFF]) + struct.pack(">Q", len(p)) + m + bytes(b ^ m[i % 4] for i, b in enumerate(p))
    try: s.sendall(frame)
    except (BrokenPipeError, ConnectionResetError): pass
    ops, _ = frames(rest(s))
    print("closed" if ops[1:] in ([], [8]) else f"opcodes {ops}")
