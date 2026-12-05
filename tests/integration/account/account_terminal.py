"""Actual controlling-PTY driver, invoked by the Rust account integration test.

All synthetic credentials and results use an inherited anonymous duplex socket.
Only public executable/source paths are arguments; stdout is never a secret pipe.
"""
import json
import os
from pathlib import Path
import socket
import struct
import sys
import tempfile

from tests.support.terminal import Terminal


def main():
    with socket.socket(fileno=os.dup(0)) as channel:
        def read_exact(size):
            value = b""
            while len(value) < size:
                part = channel.recv(size - len(value))
                if not part:
                    raise RuntimeError("anonymous test controller closed")
                value += part
            return value

        def receive():
            size = struct.unpack("!I", read_exact(4))[0]
            if not 0 < size <= 131072:
                raise RuntimeError("test frame budget")
            return json.loads(read_exact(size))

        def send(value):
            encoded = json.dumps(value).encode()
            channel.sendall(struct.pack("!I", len(encoded)) + encoded)

        data = receive()
        scenario = data["scenario"]
        operation = data["operation"]
        with tempfile.TemporaryDirectory(prefix="ekdys-account-pty-") as folder:
            chain = Path(folder) / "public.pem"
            chain.write_text(data["chain"])
            tty = Terminal(sys.argv[1], ["server", "terminal", operation, data["record"],
                                        data["profile"], data["hash"]])
            try:
                tty.answer("Type PRIVATE", "PRIVATE")
                tty.answer("Configuration root (", data["root"])
                if operation != "login-password":
                    tty.answer("Admitted client package", data["package"])
                    tty.answer("Plugin instance:", "movie")
                tty.answer("Independently selected live directory instance", data["authority"])
                tty.answer("Independently selected deployment", data["deployment"])
                tty.answer("Ordinary user ID", data["user"])
                tty.answer("Public client certificate chain", str(chain))
                tty.answer("TLS private key PEM bytes", data["key"].encode().hex())
                if operation == "login-device":
                    tty.answer("Selected device generation:", data["generation"])
                    tty.answer("Selected device public key", data["public"])
                else:
                    tty.answer("Current account password", data["password"])
                    if operation == "register-device":
                        tty.answer("Register device public key", data["public"])
                    elif operation == "revoke-device":
                        tty.answer("Revoke device generation:", data["generation"])

                def values():
                    return [json.loads(line) for line in tty.data.splitlines() if line.startswith(b'{')]

                if operation in ("login-device", "register-device"):
                    tty.until("Signature (128 hex")
                    send({"event": "signature", "message": values()[-1]["message"]})
                    reply = receive()["answer"]
                    os.write(tty.master, reply.encode() + b"\n")
                if scenario not in ("password", "cancel-signature"):
                    if operation.startswith("login-"):
                        tty.until("Account command (whoami/logout):")
                        send({"event": "command"})
                        reply = receive()["answer"]
                        os.write(tty.master, reply.encode() + b"\n")
                        if scenario not in ("configuration", "cancel"):
                            tty.answer("Account command (whoami/logout):", "logout")
                    else:
                        tty.until("exact candidate recordHash to commit:")
                        send({"event": "candidate", "candidate": values()[-1]})
                        reply = receive()["answer"]
                        if scenario != "expired":
                            os.write(tty.master, reply.encode() + b"\n")
                        if scenario in ("rotate", "saved-failure"):
                            tty.answer("new password and recordHash were independently saved. Type SAVED:",
                                       "SAVED" if scenario == "rotate" else "NO")
                error = tty.finish(data["success"], timeout=18)
                if data["success"] and error:
                    raise AssertionError("successful terminal command wrote diagnostics")
                for secret in (data["root"], data["password"], data["key"]):
                    if secret and secret.encode() in error:
                        raise AssertionError("secret escaped into error stream")
                send({"event": "finished", "values": values(), "error": error.decode()})
            finally:
                tty.close()


if __name__ == "__main__":
    main()
