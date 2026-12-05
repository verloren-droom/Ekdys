"""Real host configuration frontend; disposable PKI and loopback TLS only."""
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import sys
import tempfile
import termios
import threading
import unittest

from scripts import ROOT
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir
from tests.support.terminal import Terminal


CLI = cargo_target_dir(os.environ) / "debug/ekdys-cli"
PACKAGE = ROOT / "tests/fixtures/plugins/peer-ts"


@unittest.skipUnless(os.name == "posix" and hasattr(os, "login_tty"), "Unix controlling terminal required")
class ServerTerminalTests(unittest.TestCase):
    def setUp(self):
        if not CLI.is_file():
            self.skipTest("build workspace CLI before terminal integration tests")
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-server-terminal-")
        self.addCleanup(self.directory.cleanup)
        self.base = Path(self.directory.name)
        self.record = self.base / "servers.enc"

    def terminal(self, mode, selected=None, record=None):
        if getattr(self, "launcher", False):
            binary = Path(sys.executable)
            log = self.base / ("launcher-" + str(len(list(self.base.glob("launcher-*.json")))) + ".json")
            args = ["-m", "scripts.setup.private", "--cli", CLI, "--log", log,
                    "client", mode, record or self.record]
        else:
            binary = CLI
            args = ["server", "terminal", mode, record or self.record]
        if selected:
            args += [selected["profile"], selected["sha256"]]
        tty = Terminal(binary, args)
        self.addCleanup(tty.close)
        tty.answer("Type PRIVATE", "PRIVATE")
        if selected:
            tty.answer("Configuration root (", selected["root"])
        return tty

    def test_unified_launcher_initializes_then_reopens_original_encrypted_registry(self):
        self.launcher = True
        selected = self.initialize()
        original = self.record.read_bytes()
        tty = self.terminal("show", selected)
        tty.finish()
        self.assertEqual(self.values(tty.data)[-1]["sha256"], selected["sha256"])
        self.assertEqual(self.record.read_bytes(), original)
        self.assertNotIn(selected["root"].encode(), original)
        reports = [json.loads(path.read_text()) for path in sorted(self.base.glob("launcher-*.json"))]
        self.assertEqual([r["status"] for r in reports], ["succeeded", "succeeded"])
        for path in self.base.glob("launcher-*.json"):
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertNotIn(selected["root"], path.read_text())

    def accept(self, tty, selected, confirmation=None):
        data = tty.until("exact candidate sha256 to publish:")
        candidate = self.values(data)[-1]
        os.write(tty.master, (confirmation or candidate["sha256"]).encode() + b"\n")
        tty.finish(success=confirmation is None)
        if confirmation is None:
            self.assertEqual(self.values(tty.data)[-1], candidate)
            selected = {**selected, "sha256": candidate["sha256"]}
        return selected, tty

    @staticmethod
    def values(data):
        return [json.loads(line) for line in data.splitlines() if line.startswith(b'{')]

    def initialize(self):
        tty = self.terminal("init")
        tty.answer("Type CREATE:", "CREATE")
        data = tty.until("root and profile. Type SAVED:")
        selected = {name: re.search(pattern, data).group(1).decode() for name, pattern in [
            ("root", rb"Configuration root: ([a-f0-9]{64})"),
            ("profile", rb"Profile: ([a-f0-9]{64})")]}
        self.assertNotEqual(selected["root"], selected["profile"])
        os.write(tty.master, b"SAVED\n")
        return self.accept(tty, selected)[0]

    def change(self, selected, action, answers=(), confirmation=None):
        tty = self.terminal("change", selected)
        tty.answer("Change operation (", action)
        for prompt, answer in answers:
            tty.answer(prompt, str(answer))
        return self.accept(tty, selected, confirmation)

    def pki(self):
        def run(*args):
            return subprocess.run(["openssl", *args], cwd=self.base, capture_output=True,
                                  timeout=10, check=True).stdout
        run("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-nodes", "-subj", "/CN=synthetic-host-root", "-days", "2",
            "-keyout", "root.key", "-out", "roots.pem",
            "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        run("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-nodes", "-subj", "/CN=synthetic-host-leaf", "-keyout", "leaf.key", "-out", "leaf.csr")
        (self.base / "leaf.ext").write_text("basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n")
        run("x509", "-req", "-in", "leaf.csr", "-CA", "roots.pem", "-CAkey", "root.key",
            "-CAcreateserial", "-out", "leaf.pem", "-days", "2", "-extfile", "leaf.ext")
        (self.base / "index").write_text("")
        (self.base / "serial").write_text("1000\n")
        (self.base / "crlnumber").write_text("01\n")
        (self.base / "ca.cnf").write_text("[ca]\ndefault_ca=synthetic\n[synthetic]\ndatabase=index\nserial=serial\ncrlnumber=crlnumber\ncertificate=roots.pem\nprivate_key=root.key\ndefault_md=sha256\ndefault_crl_days=1\n")
        run("ca", "-gencrl", "-config", "ca.cnf", "-out", "crls.pem")
        return hashlib.sha256(run("x509", "-in", "leaf.pem", "-outform", "DER")).hexdigest()

    def profile_answers(self, name, port, certificate):
        return [
            ("Local server ID:", name), ("HTTPS origin (", f"https://localhost:{port}"),
            ("Independently selected IPv4:", "127.0.0.1"),
            ("leaf certificate SHA256:", certificate),
            ("CRL file SHA256:", hashlib.sha256((self.base / "crls.pem").read_bytes()).hexdigest()),
            ("public roots PEM file:", self.base / "roots.pem"),
            ("public CRL PEM file:", self.base / "crls.pem")]

    def add(self, selected, name, port, certificate):
        return self.change(selected, "add", self.profile_answers(name, port, certificate))[0]

    def test_replace_keeps_references_and_requires_exact_confirmation_after_cancel_or_refusal(self):
        selected = self.initialize()
        certificate = self.pki()
        selected = self.add(selected, "nas", 443, certificate)
        selected, _ = self.change(selected, "default", [("Default server ID (", "nas")])
        selected, _ = self.change(selected, "bind", [("Admitted client package", PACKAGE),
            ("Plugin instance:", "cinema"), ("Target server ID,", "nas")])
        original = self.record.read_bytes()
        tty = self.terminal("show", selected)
        tty.finish()
        before = self.values(tty.data)[-1]
        # Independent synthetic root and leaf, never learned from a server.
        replacement = self.pki()
        answers = self.profile_answers("nas", 8443, replacement)
        unchanged, _ = self.change(selected, "replace", answers, confirmation="0" * 64)
        self.assertEqual(unchanged, selected)
        self.assertEqual(self.record.read_bytes(), original)
        tty = self.terminal("change", selected)
        tty.answer("Change operation (", "replace")
        for prompt, answer in answers:
            tty.answer(prompt, str(answer))
        tty.until("exact candidate sha256 to publish:")
        os.write(tty.master, b"\x03")
        self.assertIn(b"terminal_cancelled", tty.finish(False))
        self.assertEqual(self.record.read_bytes(), original)
        tty = self.terminal("change", selected)
        tty.answer("Change operation (", "replace")
        for prompt, answer in self.profile_answers("missing", 8443, replacement):
            tty.answer(prompt, str(answer))
        self.assertIn(b"server_not_found", tty.finish(False))
        self.assertEqual(self.record.read_bytes(), original)
        selected, completed = self.change(selected, "replace", answers)
        after = self.values(completed.data)[-1]
        self.assertEqual(after["default"], before["default"])
        self.assertEqual(after["bindings"], before["bindings"])
        self.assertEqual(after["revision"], before["revision"] + 1)
        self.assertEqual(after["servers"][0]["origin"], "https://localhost:8443")
        self.assertEqual(after["servers"][0]["certificateSha256"], replacement)
        self.assertEqual(after["servers"][0]["rootsSha256"],
                         hashlib.sha256((self.base / "roots.pem").read_bytes()).hexdigest())
        self.assertNotEqual(certificate, replacement)
        tty = self.terminal("show", selected)
        tty.finish()
        self.assertEqual(self.values(tty.data)[-1], after)
        self.assertEqual(self.record.stat().st_size, len(original))
        for text in [selected["root"], "https://", "cinema", "nas"]:
            self.assertNotIn(text.encode(), self.record.read_bytes())

    def test_host_default_override_health_and_failure_without_fallback(self):
        selected = self.initialize()
        certificate = self.pki()
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
        context.load_cert_chain(self.base / "leaf.pem", self.base / "leaf.key")
        with socket.socket() as listener, socket.socket() as failed:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(5)
            # Bound without listen: selected target deterministically refuses;
            # the live default listener must not receive a fallback connection.
            failed.bind(("127.0.0.1", 0))
            selected = self.add(selected, "nas-a", listener.getsockname()[1], certificate)
            selected = self.add(selected, "nas-b", failed.getsockname()[1], certificate)
            selected, _ = self.change(selected, "default", [("Default server ID (", "nas-a")])
            selected, _ = self.change(selected, "bind", [("Admitted client package", PACKAGE),
                ("Plugin instance:", "cinema"), ("Target server ID,", "nas-b")])
            tty = self.terminal("probe", selected)
            tty.answer("Admitted client package", str(PACKAGE))
            tty.answer("Plugin instance:", "cinema")
            self.assertIn(b"server_connect_failed", tty.finish(False))
            listener.setblocking(False)
            with self.assertRaises(BlockingIOError):
                listener.accept()
            listener.settimeout(5)
            selected, _ = self.change(selected, "unbind", [("Plugin instance to follow", "cinema")])
            observed, errors = [], []

            def serve():
                try:
                    client, _ = listener.accept()
                    client.settimeout(5)
                    with context.wrap_socket(client, server_side=True) as tls:
                        request = b""
                        while b"\r\n\r\n" not in request and len(request) <= 8192:
                            request += tls.recv(1024)
                        observed.append(request)
                        body = b'{"transport":"ready"}'
                        tls.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: " + str(len(body)).encode()
                                    + b"\r\nConnection: close\r\n\r\n" + body)
                        # Send authenticated close_notify. Peer may close its
                        # TCP side after observing our normal TLS EOF.
                        try:
                            tls.unwrap().close()
                        except (ssl.SSLEOFError, ConnectionResetError):
                            pass
                except Exception as error:
                    errors.append(error)

            thread = threading.Thread(target=serve)
            thread.start()
            try:
                tty = self.terminal("probe", selected)
                tty.answer("Admitted client package", str(PACKAGE))
                tty.answer("Plugin instance:", "cinema")
                tty.finish()
                self.assertEqual(self.values(tty.data)[-1], {
                    "server": "nas-a", "transport": "ready", "accountAuthenticated": False})
            finally:
                thread.join(timeout=6)
            self.assertFalse(thread.is_alive())
            self.assertEqual(errors, [])
            self.assertEqual(len(observed), 1)
            self.assertTrue(observed[0].startswith(b"GET /health HTTP/1.1\r\n"))
        self.assertEqual(self.record.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.record.stat().st_size, 524384)
        for text in [selected["root"], selected["profile"], "https://", "cinema", "nas-a"]:
            self.assertNotIn(text.encode(), self.record.read_bytes())

    def test_confirmation_source_integrity_local_override_and_recovery(self):
        selected = self.initialize()
        original = self.record.read_bytes()
        unchanged, _ = self.change(selected, "bind", [("Admitted client package", PACKAGE),
            ("Plugin instance:", "local-test"), ("Target server ID,", "local")], confirmation="0" * 64)
        self.assertEqual(unchanged, selected)
        self.assertEqual(self.record.read_bytes(), original)
        selected, _ = self.change(selected, "bind", [("Admitted client package", PACKAGE),
            ("Plugin instance:", "local-test"), ("Target server ID,", "local")])
        tty = self.terminal("show", selected)
        tty.finish()
        self.assertEqual(self.values(tty.data)[-1]["bindings"][0]["route"], {"mode": "local"})
        tty = self.terminal("probe", selected)
        tty.answer("Admitted client package", str(PACKAGE))
        tty.answer("Plugin instance:", "local-test")
        self.assertIn(b"server_binding_local", tty.finish(False))
        tty = self.terminal("show", {**selected, "sha256": "0" * 64})
        self.assertIn(b"server_registry_hash_mismatch", tty.finish(False))
        tty = self.terminal("show", {**selected, "root": "1" * 64})
        self.assertIn(b"server_registry_authentication", tty.finish(False))
        tty = self.terminal("show", selected)
        tty.finish()
        self.assertEqual(self.values(tty.data)[-1]["sha256"], selected["sha256"])

    def test_cancel_mode_change_help_and_invalid_arguments_create_no_record(self):
        for value in [b"\x03", b"PRIVATE\nCREATE\n"]:
            tty = Terminal(CLI, ["server", "terminal", "init", str(self.record)])
            self.addCleanup(tty.close)
            tty.until("Type PRIVATE")
            os.write(tty.master, value)
            if value.startswith(b"PRIVATE"):
                tty.until("Type CREATE:")
                os.write(tty.master, b"\x04")
            self.assertIn(b"terminal_cancelled", tty.finish(False))
            self.assertFalse(self.record.exists())
        tty = Terminal(CLI, ["server", "terminal", "init", str(self.record)])
        self.addCleanup(tty.close)
        tty.until("Type PRIVATE")
        changed = termios.tcgetattr(tty.slave)
        changed[3] |= termios.ECHO
        termios.tcsetattr(tty.slave, termios.TCSANOW, changed)
        os.write(tty.master, b"X")
        self.assertIn(b"terminal_mode_changed", tty.finish(False))
        for args, expected in [(["init", self.record], b"private_terminal_required"),
                               (["unknown", self.record], b"server_arguments_invalid"),
                               (["show", self.record, "bad", "bad"], b"server_arguments_invalid"),
                               (["init", "relative"], b"server_arguments_invalid")]:
            result = subprocess.run([CLI, "server", "terminal", *map(str, args)],
                                    stdin=subprocess.DEVNULL, capture_output=True,
                                    start_new_session=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
            self.assertIn(expected, result.stderr)
        for action in ("login-password", "login-device", "register-device", "revoke-device", "rotate-password"):
            for selection, expected in [(["11" * 32, "22" * 32], b"private_terminal_required"),
                                        (["bad", "bad"], b"server_arguments_invalid")]:
                result = subprocess.run([CLI, "server", "terminal", action, str(self.record), *selection],
                                        stdin=subprocess.DEVNULL, capture_output=True,
                                        start_new_session=True, timeout=5)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertIn(expected, result.stderr)
        result = subprocess.run([CLI, "server", "terminal", "--help"], capture_output=True,
                                start_new_session=True, timeout=5)
        self.assertEqual(result.returncode, 0)
        self.assertIn(b"CURRENT_SHA256", result.stdout)
        self.assertFalse(self.record.exists())
