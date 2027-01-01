#!/usr/bin/env python3
"""Entra en la consola web de un contenedor, como un navegador: pulsa Intro, espera «login:» y escribe root y su contraseña.

    console.py <puerto> <fichero de cookies de curl> <contenedor> [contraseña]

Sin contraseña, le basta con «login:». Acaba en 0 si dentro responde."""
import base64, os, re, socket, ssl, struct, sys, time

port, jar, name = sys.argv[1:4]
password = sys.argv[4] if len(sys.argv) > 4 else None
fields = [l.rstrip("\n").split("\t") for l in open(jar)]
cookies = "; ".join(f"{f[5]}={f[6]}" for f in fields if len(f) == 7)
ctx = ssl._create_unverified_context()
s = ctx.wrap_socket(socket.create_connection(("127.0.0.1", int(port)), 10))
s.sendall(
    f"GET /api/instances/{name}/console/serial HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://127.0.0.1:{port}\r\n"
    f"Cookie: {cookies}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n"
    f"Sec-WebSocket-Protocol: binary\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\n\r\n".encode()
)
data = b""


def wait(pattern, start, seconds=10):
    """Lo recibido hasta que aparece; las cabeceras de las tramas son bytes sueltos que no estorban."""
    global data
    end = time.time() + seconds
    while not re.search(pattern, data[start:]):
        s.settimeout(max(end - time.time(), 0.01))
        try:
            more = s.recv(65536)
        except TimeoutError:
            more = b""
        if not more:
            sys.exit(f"{name}: no apareció {pattern!r}: {data[-600:]!r}")
        data += more
    return len(data)


def send(text):
    body, mask = text.encode(), os.urandom(4)
    s.sendall(struct.pack("!BB", 0x82, 0x80 | len(body)) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(body)))


at = wait(rb"HTTP/1\.1 101 ", 0)
time.sleep(1)
send("\r")
at = wait(rb"login: ", at)
if password:
    send("root\r")
    at = wait(rb"[Pp]assword: ", at)
    send(password + "\r")
    time.sleep(2)
    send("echo dentro-$((40+2))\r")
    wait(rb"dentro-42", at)
print(f"{name}: consola ok")
