#!/usr/bin/env python3
"""A pretend Tapo camera, to work on the application without waking the real one.

    python3 mock_camera.py [port]      then watch 127.0.0.1:<port>, password "cocotte"

It speaks the real protocol (Digest sign-in, AES-128-CBC parts, G.711 sound under Tapo's
private stream type) and plays a test picture in a loop. Needs ffmpeg and pycryptodome.
"""

import hashlib
import json
import re
import socketserver
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from Crypto.Cipher import AES
from Crypto.Util.Padding import pad

PASSWORD = "cocotte"
SECONDS = 30
REALM = "TP-Link IP-Camera"
NONCE = "aabbccdd11223344"
MEDIA_NONCE = "0011223344556677"
PACKET = 188


def md5(text):
    return hashlib.md5(text.encode())


def checksum(data):
    """CRC-32/MPEG-2, as in transport stream tables."""
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte << 24
        for _ in range(8):
            crc = (crc << 1 ^ (0x04C11DB7 if crc & 0x80000000 else 0)) & 0xFFFFFFFF
    return crc.to_bytes(4, "big")


def test_media():
    """A moving picture with a tone, its sound announced the way Tapo does."""
    path = Path(tempfile.mkdtemp(prefix="mock-camera-")) / "media.ts"
    subprocess.run(
        ["/usr/bin/ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=2560x1440:rate=15"]
        + ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=8000", "-t", str(SECONDS)]
        + ["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "30"]
        + ["-pix_fmt", "yuv420p", "-c:a", "pcm_alaw", "-streamid", "0:68", "-streamid", "1:69"]
        + ["-f", "mpegts", str(path)],
        check=True,
    )
    media = bytearray(path.read_bytes())
    for start in range(0, len(media), PACKET):
        section = start + 5
        if media[start + 1] & 0x40 and media[start + 4 : start + 6] == b"\x00\x02":
            end = section + 3 + (media[section + 1] & 0x0F) * 256 + media[section + 2] - 4
            position = section + 12 + (media[section + 10] & 0x0F) * 256 + media[section + 11]
            while position < end:
                if media[position] not in (0x1B, 0x24):
                    media[position] = 0x90
                position += 5 + (media[position + 3] & 0x0F) * 256 + media[position + 4]
            media[end : end + 4] = checksum(media[section:end])
    return bytes(media)


class Camera(socketserver.StreamRequestHandler):
    def head(self):
        return b"".join(iter(self.rfile.readline, b"\r\n")).decode()

    def part(self, kind, body, encrypted):
        flag = int(encrypted)
        self.wfile.write(
            f"----device-stream-boundary--\r\nContent-Type: {kind}\r\nX-If-Encrypt: {flag}\r\n"
            f"X-Session-Id: 1\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body + b"\r\n"
        )

    def handle(self):
        try:
            self.serve()
        except (BrokenPipeError, ConnectionResetError):
            print("viewer left", flush=True)

    def serve(self):
        if not self.head():
            return
        self.wfile.write(
            f'HTTP/1.0 401 Unauthorized\r\nContent-Length: 0\r\nWWW-Authenticate: Digest '
            f'realm="{REALM}",algorithm="MD5",encrypt_type="3",qop="auth",nonce="{NONCE}",'
            f'opaque="64"\r\n\r\n'.encode()
        )
        head = self.head()
        if not head:
            return
        secret = hashlib.sha256(PASSWORD.encode()).hexdigest().upper()
        nonce = re.search(r' cnonce="([^"]*)"', head)[1]
        identity = md5(f"admin:{REALM}:{secret}").hexdigest()
        request = md5("POST:/stream").hexdigest()
        expected = md5(f"{identity}:{NONCE}:00000001:{nonce}:auth:{request}").hexdigest()
        if re.search(r' response="([^"]*)"', head)[1] != expected:
            print("wrong password", flush=True)
            self.wfile.write(b"HTTP/1.0 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
            return
        self.wfile.write(
            f'HTTP/1.0 200 OK\r\nKey-Exchange: username="admin" nonce="{MEDIA_NONCE}"\r\n\r\n'.encode()
        )
        length = int(re.search(r"Content-Length: (\d+)", self.head())[1])
        print("viewer:", self.rfile.read(length).decode(), flush=True)
        answer = {"type": "response", "seq": 1, "params": {"error_code": 0, "session_id": "1"}}
        self.part("application/json", json.dumps(answer).encode(), False)

        key, iv = md5(f"{MEDIA_NONCE}:{secret}").digest(), md5(f"admin:{MEDIA_NONCE}").digest()
        size = PACKET * 40
        parts = [MEDIA[start : start + size] for start in range(0, len(MEDIA), size)]
        while True:
            start = time.monotonic()
            for index, part in enumerate(parts):
                time.sleep(max(0, start + index * SECONDS / len(parts) - time.monotonic()))
                encrypted = AES.new(key, AES.MODE_CBC, iv).encrypt(pad(part, 16))
                self.part("video/mp2t", encrypted, True)


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 18800
    MEDIA = test_media()
    with Server(("127.0.0.1", port), Camera) as server:
        print(f"camera ready on 127.0.0.1:{port}", flush=True)
        server.serve_forever()
