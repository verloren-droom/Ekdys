"""Bounded synthetic HTTPS and WebSocket client for server verification."""
import base64
import hashlib
import ipaddress
import json
import secrets
import socket
import time
from urllib.parse import urlsplit

from scripts.ekdys_tools.server_fixture import RFC1918_NETWORKS


MAX_HTTP_BYTES = 8192
MAX_FRAME_BYTES = 24576
IO_SECONDS = 3


def _remaining(deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise AssertionError("server_client_io_deadline")
    return remaining


def _read_exact(stream, count, deadline):
    data = bytearray()
    while len(data) < count:
        stream.settimeout(_remaining(deadline))
        part = stream.recv(count - len(data))
        if not part:
            raise AssertionError("server_client_incomplete_frame")
        data.extend(part)
    return bytes(data)


def _read_head(stream, deadline):
    data = bytearray()
    while not data.endswith(b"\r\n\r\n"):
        if len(data) == MAX_HTTP_BYTES:
            raise AssertionError("server_client_http_limit")
        data.extend(_read_exact(stream, 1, deadline))
    lines = bytes(data).decode("ascii").split("\r\n")
    headers = {}
    for line in lines[1:-2]:
        name, separator, value = line.partition(":")
        if not separator or name.lower() in headers:
            raise AssertionError("server_client_invalid_http_header")
        headers[name.lower()] = value.strip()
    return lines[0], headers


def _connect(origin, context, deadline):
    address = urlsplit(origin)
    hostname = address.hostname
    try:
        host = ipaddress.IPv4Address("127.0.0.1" if hostname == "localhost" else hostname)
    except (ipaddress.AddressValueError, TypeError):
        raise AssertionError("server_client_origin_invalid") from None
    if (address.scheme != "https" or not address.port
            or (hostname != "localhost" and not any(
                host in network for network in RFC1918_NETWORKS
            ))):
        raise AssertionError("server_client_origin_invalid")
    tcp = socket.create_connection((str(host), address.port), timeout=_remaining(deadline))
    try:
        tcp.settimeout(_remaining(deadline))
        return context.wrap_socket(tcp, server_hostname=hostname)
    except BaseException:
        tcp.close()
        raise


def request(origin, context, method, path, body=b"", extra=()):
    deadline = time.monotonic() + IO_SECONDS
    authority = urlsplit(origin).netloc
    headers = [f"Host: {authority}", f"Content-Length: {len(body)}", *extra]
    request = (f"{method} {path} HTTP/1.1\r\n" + "\r\n".join(headers) + "\r\n\r\n").encode("ascii") + body
    with _connect(origin, context, deadline) as stream:
        stream.settimeout(_remaining(deadline))
        stream.sendall(request)
        status, headers = _read_head(stream, deadline)
        size = int(headers.get("content-length", "0"))
        if not 0 <= size <= 1024:
            raise AssertionError("server_client_http_body_limit")
        if size:
            _read_exact(stream, size, deadline)
        return status, headers


def login(origin, context, token):
    status, headers = request(origin, context, "POST", "/session",
                               json.dumps({"credential": token}).encode(),
                               ("Content-Type: application/json",))
    if status != "HTTP/1.1 200 OK":
        raise AssertionError("server_client_login_failed")
    cookie = headers["set-cookie"].partition(";")[0]
    if not cookie.startswith("__Host-ekdys_session="):
        raise AssertionError("server_client_cookie_missing")
    return cookie


class WebSocket:
    """One bounded test connection; the server remains the sole identity owner."""
    def __init__(self, origin, context, cookie):
        self.stream = None
        deadline = time.monotonic() + IO_SECONDS
        stream = _connect(origin, context, deadline)
        try:
            key = base64.b64encode(secrets.token_bytes(16)).decode("ascii")
            stream.settimeout(_remaining(deadline))
            stream.sendall((f"GET /ws HTTP/1.1\r\nHost: {urlsplit(origin).netloc}\r\n"
                            "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
                            f"Sec-WebSocket-Key: {key}\r\nCookie: {cookie}\r\n\r\n").encode("ascii"))
            status, headers = _read_head(stream, deadline)
            expected = base64.b64encode(hashlib.sha1(
                (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode("ascii")).digest()).decode("ascii")
            if status != "HTTP/1.1 101 Switching Protocols" or headers.get("sec-websocket-accept") != expected:
                raise AssertionError("server_client_upgrade_failed")
            self.stream = stream
            self.snapshot = self.read_json()
            if self.snapshot.get("kind") != "snapshot" or self.snapshot.get("version") != 1:
                raise AssertionError("server_client_initial_snapshot_missing")
        except BaseException:
            stream.close()
            self.stream = None
            raise

    def close(self):
        if self.stream is not None:
            self.stream.close()
            self.stream = None

    def send(self, value):
        self._send_frame(0x81, json.dumps(value, separators=(",", ":")).encode())

    def ping(self, payload):
        if len(payload) > 125:
            raise ValueError("server_client_ping_limit")
        self._send_frame(0x89, payload)
        if self._read_frame(0x8a) != payload:
            raise AssertionError("server_client_pong_mismatch")

    def _send_frame(self, opcode, payload):
        if len(payload) > 16384:
            raise AssertionError("server_client_outbound_frame_limit")
        mask = secrets.token_bytes(4)
        header = bytes((opcode, 0x80 | len(payload))) if len(payload) < 126 else bytes((opcode, 0xfe)) + len(payload).to_bytes(2, "big")
        self.stream.settimeout(IO_SECONDS)
        self.stream.sendall(header + mask + bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload)))

    def read_json(self):
        return json.loads(self._read_frame(0x81))

    def _read_frame(self, opcode):
        deadline = time.monotonic() + IO_SECONDS
        first, second = _read_exact(self.stream, 2, deadline)
        if first != opcode or second & 0x80:
            raise AssertionError("server_client_unexpected_server_frame")
        size = second & 0x7f
        if size == 126:
            size = int.from_bytes(_read_exact(self.stream, 2, deadline), "big")
        elif size == 127:
            size = int.from_bytes(_read_exact(self.stream, 8, deadline), "big")
        if size > MAX_FRAME_BYTES:
            raise AssertionError("server_client_server_frame_limit")
        return _read_exact(self.stream, size, deadline)

    def receive_snapshot(self):
        value = self.read_json()
        if value.get("kind") != "snapshot":
            raise AssertionError("server_client_expected_snapshot")
        self.snapshot = value
        return value
