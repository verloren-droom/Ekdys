"""Explicit subject IDs through real trusted startup, TLS sessions and WSS input."""
from contextlib import ExitStack
from dataclasses import dataclass, field
import base64
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit

from scripts import ROOT
from scripts.ekdys_tools import server_fixture
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir


SERVER = cargo_target_dir(os.environ) / "debug/ekdys-server"
WORKER = cargo_target_dir(os.environ) / "debug/ekdys-worker"
MAX_HTTP_BYTES = 8192
MAX_FRAME_BYTES = 24576
IO_SECONDS = 3


def _remaining(deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise AssertionError("subject_flow_io_deadline")
    return remaining


def _read_exact(stream, count, deadline):
    data = bytearray()
    while len(data) < count:
        stream.settimeout(_remaining(deadline))
        part = stream.recv(count - len(data))
        if not part:
            raise AssertionError("subject_flow_incomplete_frame")
        data.extend(part)
    return bytes(data)


def _read_head(stream, deadline):
    data = bytearray()
    while not data.endswith(b"\r\n\r\n"):
        if len(data) == MAX_HTTP_BYTES:
            raise AssertionError("subject_flow_http_limit")
        data.extend(_read_exact(stream, 1, deadline))
    lines = bytes(data).decode("ascii").split("\r\n")
    headers = {}
    for line in lines[1:-2]:
        name, separator, value = line.partition(":")
        if not separator or name.lower() in headers:
            raise AssertionError("subject_flow_invalid_http_header")
        headers[name.lower()] = value.strip()
    return lines[0], headers


def _connect(origin, context, deadline):
    address = urlsplit(origin)
    if address.scheme != "https" or address.hostname != "localhost" or address.port is None:
        raise AssertionError("subject_flow_origin_not_loopback")
    tcp = socket.create_connection(("127.0.0.1", address.port), timeout=_remaining(deadline))
    try:
        tcp.settimeout(_remaining(deadline))
        return context.wrap_socket(tcp, server_hostname="localhost")
    except BaseException:
        tcp.close()
        raise


def _request(origin, context, method, path, body=b"", extra=()):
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
            raise AssertionError("subject_flow_http_body_limit")
        if size:
            _read_exact(stream, size, deadline)
        return status, headers


def _login(origin, context, token):
    status, headers = _request(origin, context, "POST", "/session",
                               json.dumps({"credential": token}).encode(),
                               ("Content-Type: application/json",))
    if status != "HTTP/1.1 200 OK":
        raise AssertionError("subject_flow_login_failed")
    cookie = headers["set-cookie"].partition(";")[0]
    if not cookie.startswith("__Host-ekdys_session="):
        raise AssertionError("subject_flow_cookie_missing")
    return cookie


class _WebSocket:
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
                raise AssertionError("subject_flow_upgrade_failed")
            self.stream = stream
            self.snapshot = self.read_json()
            if self.snapshot.get("kind") != "snapshot" or self.snapshot.get("version") != 1:
                raise AssertionError("subject_flow_initial_snapshot_missing")
        except BaseException:
            stream.close()
            self.stream = None
            raise

    def close(self):
        if self.stream is not None:
            self.stream.close()
            self.stream = None

    def send(self, value):
        payload = json.dumps(value, separators=(",", ":")).encode()
        if len(payload) > 16384:
            raise AssertionError("subject_flow_client_frame_limit")
        mask = secrets.token_bytes(4)
        header = bytes((0x81, 0x80 | len(payload))) if len(payload) < 126 else bytes((0x81, 0xfe)) + len(payload).to_bytes(2, "big")
        self.stream.settimeout(IO_SECONDS)
        self.stream.sendall(header + mask + bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload)))

    def read_json(self):
        deadline = time.monotonic() + IO_SECONDS
        first, second = _read_exact(self.stream, 2, deadline)
        if first != 0x81 or second & 0x80:
            raise AssertionError("subject_flow_unexpected_server_frame")
        size = second & 0x7f
        if size == 126:
            size = int.from_bytes(_read_exact(self.stream, 2, deadline), "big")
        elif size == 127:
            size = int.from_bytes(_read_exact(self.stream, 8, deadline), "big")
        if size > MAX_FRAME_BYTES:
            raise AssertionError("subject_flow_server_frame_limit")
        return json.loads(_read_exact(self.stream, size, deadline))

    def receive_snapshot(self):
        value = self.read_json()
        if value.get("kind") != "snapshot":
            raise AssertionError("subject_flow_expected_snapshot")
        self.snapshot = value
        return value


@dataclass(frozen=True)
class _StartupConfiguration:
    tokens: list[str | None] = field(repr=False)
    trusted_key: str
    administrator: server_fixture._ControlCredentials = field(repr=False)
    envelope: bytes


class SubjectFlowTests(unittest.TestCase):
    def create_configuration(self, entries, root_seed, *, administrator=None, authorization=None,
                             authorization_state=None):
        """Own independent synthetic current material before any file is loaded."""
        if administrator is None:
            seed, administrator_key = server_fixture._new_administrator(SERVER)
        else:
            seed, administrator_key = administrator.seed, administrator.public_key
        if authorization is None:
            authorization = server_fixture.reference_authorization()
        document = {"administrator": {"id": "administrator:owner", "publicKey": administrator_key},
                    "authorizationState": authorization_state, "authorization": authorization, "subjects": [{"id": subject, "credentialHash": None if token is None else hashlib.sha256(
                b"Ekdys bootstrap credential\0" + token.encode("ascii")).hexdigest()}
                for subject, token in entries]}
        payload = json.dumps(document, separators=(",", ":"))
        proof = server_fixture._sign_payload(SERVER, "--sign-bootstrap", root_seed, payload,
                                           server_fixture.MAX_BOOTSTRAP_PAYLOAD_BYTES, "bootstrap_signing_failed")
        control = server_fixture._ControlCredentials(seed, administrator_key,
                                                   hashlib.sha256(payload.encode("utf-8")).hexdigest(),
                                                   server_fixture.startup_approval_count(authorization))
        envelope = json.dumps({"payload": payload, "signature": proof["signature"]}).encode("utf-8")
        return _StartupConfiguration([token for _, token in entries], proof["publicKey"], control, envelope)

    @staticmethod
    def write_configuration(path, configuration):
        with open(path, "wb", opener=lambda name, flags: os.open(name, flags, 0o600)) as output:
            output.write(configuration.envelope)
        path.chmod(0o600)

    @staticmethod
    def write_checkpoint(directory, configuration, *, candidate=None):
        """Construct explicit offline fixture state, including interrupted publication."""
        parent = directory / "checkpoint"
        parent.mkdir(mode=0o700, exist_ok=True)
        state = {"phase": "ready", "root": configuration.trusted_key,
                 "hash": configuration.administrator.configuration_hash}
        if candidate is not None:
            state = {"phase": "pending", "root": configuration.trusted_key,
                     "oldHash": configuration.administrator.configuration_hash,
                     "newHash": candidate.administrator.configuration_hash}
        path = parent / "current.json"
        with open(path, "w", encoding="utf-8", opener=lambda name, flags: os.open(name, flags, 0o600)) as output:
            json.dump(state, output, separators=(",", ":"))
            output.write("\n")
        path.chmod(0o600)

    def start_server(self, directory, configuration, *, write_file=True):
        """Use the supplied current pin, never derive trust from the file being read."""
        path = directory / "credentials.json"
        if write_file:
            self.write_configuration(path, configuration)
            self.write_checkpoint(directory, configuration)
        else:
            self.assertEqual(path.read_bytes(), configuration.envelope)
            self.assertEqual(json.loads((directory / "checkpoint/current.json").read_text()), {
                "phase": "ready", "root": configuration.trusted_key,
                "hash": configuration.administrator.configuration_hash,
            })
        server_process = server_fixture.ServerProcess(
            SERVER, WORKER, directory,
            bootstrap_credentials=(configuration.tokens, configuration.trusted_key, configuration.administrator),
        )
        self.addCleanup(server_process.close)
        server_process.control("stop extension")
        return server_process

    def assert_rollback_rejected(self, directory, old, current):
        """An old valid signature cannot pass the independently retained new pin."""
        processes = []
        create = subprocess.Popen
        checkpoint = directory / "checkpoint/current.json"
        original_checkpoint = checkpoint.read_bytes()
        self.write_checkpoint(directory, current)

        self.write_configuration(directory / "credentials.json", old)

        with tempfile.TemporaryFile() as diagnostic:
            def capture(*arguments, **options):
                if arguments[0][0] != str(SERVER.resolve()):
                    return create(*arguments, **options)
                self.assertEqual(arguments[0][1], "--serve")
                self.assertEqual(arguments[0][6:8], [current.trusted_key, current.administrator.configuration_hash])
                options["stderr"] = diagnostic
                process = create(*arguments, **options)
                processes.append(process)
                return process

            try:
                with patch.object(server_fixture.subprocess, "Popen", side_effect=capture):
                    with self.assertRaisesRegex(RuntimeError, "^server_control_closed$"):
                        server_fixture.ServerProcess(
                            SERVER, WORKER, directory,
                            bootstrap_credentials=(current.tokens, current.trusted_key, current.administrator),
                        )
            finally:
                checkpoint.write_bytes(original_checkpoint)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"bootstrap_configuration_mismatch\n")
        self.assertEqual(len(processes), 1)
        process = processes[0]
        self.assertEqual(process.returncode, 1)
        self.assertTrue(process.stdin.closed)
        self.assertTrue(process.stdout.closed)
        with self.assertRaises(ProcessLookupError):
            os.killpg(process.pid, 0)
        self.assertEqual((directory / "credentials.json").read_bytes(), old.envelope)

    def assert_stopped(self, server_process, process):
        self.assertEqual(process.returncode, 0)
        self.assertFalse(server_process.reader.is_alive())
        with self.assertRaises(ProcessLookupError):
            os.killpg(process.pid, 0)

    def assert_cookie_rejected(self, origin, context, cookie):
        key = base64.b64encode(secrets.token_bytes(16)).decode("ascii")
        status, _ = _request(origin, context, "GET", "/ws", extra=(
            "Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13",
            f"Sec-WebSocket-Key: {key}", f"Cookie: {cookie}",
        ))
        self.assertEqual(status, "HTTP/1.1 401 Unauthorized")

    def assert_credential_rejected(self, origin, context, token):
        status, _ = _request(origin, context, "POST", "/session",
                             json.dumps({"credential": token}).encode(),
                             ("Content-Type: application/json",))
        self.assertEqual(status, "HTTP/1.1 401 Unauthorized")

    def assert_policy_status(self, status, baseline, *, calls=None):
        self.assertEqual({**status, "execution": baseline["execution"]}, baseline)
        execution = status["execution"]
        previous = baseline["execution"]
        if calls is None:
            self.assertEqual(execution["count"], 1, "startup calls the application once")
        else:
            self.assertEqual(execution["count"], previous["count"] + calls)
            self.assertGreaterEqual(execution["max_us"], previous["max_us"])
            self.assertGreaterEqual(execution["total_us"], previous["total_us"])

    def send_and_observe(self, sender, peer, subject, text, expected_floor):
        request_id = expected_floor + 1
        expected_rows = [item["text"] for item in sender.snapshot["view"]["items"]]
        expected_rows.append(subject + ": " + text)
        sender.send({"version": 1, "kind": "input", "id": request_id,
                     "revision": sender.snapshot["revision"], "inputRevision": sender.snapshot["inputRevision"],
                     "action": "send", "value": text})
        result = sender.read_json()
        self.assertEqual((result["kind"], result["id"], result["status"], result["code"]),
                         ("result", request_id, "accepted", "memory_accepted"))
        snapshot = sender.receive_snapshot()
        if peer is not None:
            other = peer.receive_snapshot()
            self.assertEqual(snapshot["view"], other["view"])
            self.assertEqual(snapshot["revision"], other["revision"])
        self.assertEqual([item["text"] for item in snapshot["view"]["items"]], expected_rows)
        self.assertEqual(snapshot["requestFloor"], request_id)
        return request_id

    def publish_configuration(self, directory, previous, candidate, *, error=None):
        """Use the formal writer with independently retained old and new pins."""
        with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
            def exchange(child):
                child.communicate(input=candidate.envelope, timeout=5)
            _, code, outlived = run_process_group(
                [str(SERVER), "--publish-credentials", str(directory / "credentials.json"),
                 str(directory / "checkpoint/current.json"), previous.trusted_key,
                 previous.administrator.configuration_hash, candidate.administrator.configuration_hash],
                exchange, cwd=ROOT, stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
            )
            output.seek(0)
            diagnostic.seek(0)
            stdout, stderr = output.read(257), diagnostic.read(1025)
        self.assertFalse(outlived)
        self.assertEqual(code, 0 if error is None else 1)
        if error is None:
            self.assertEqual(stdout, ("configuration_published " + candidate.administrator.configuration_hash + "\n").encode("ascii"))
            self.assertEqual(stderr, b"")
        else:
            self.assertEqual(stdout, b"")
            self.assertEqual(stderr, (error + "\n").encode("ascii"))

    def assert_approval_rejected_by_policy(self, server):
        replies = []
        request = server._request

        def observe(command):
            response = request(command)
            replies.append((command, response))
            return response

        # The original explicit consent is still required. A yes cannot cross
        # the signed ceiling; observe the actual rejection after that yes.
        with patch.object(server, "_request", side_effect=observe):
            with self.assertRaisesRegex(RuntimeError, "^server_approval_rejected$"):
                server.approve("approve extension read", allow=True)
        self.assertEqual(replies[-1], ("yes", "control_rejected policy_denied"))

    def test_signed_capability_ceiling_revokes_extension_without_disrupting_sessions_and_survives_restart(self):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build current workspace before this real TLS journey")
        alice, bob = "subject:alice", "subject:bob"
        alice_token, bob_token = secrets.token_hex(32), secrets.token_hex(32)
        entries = [(alice, alice_token), (bob, bob_token)]
        root_seed = secrets.token_bytes(32)
        original = self.create_configuration(entries, root_seed)
        authorization = server_fixture.reference_authorization()
        authorization[1]["capabilities"].remove("host.event.read")
        restricted = self.create_configuration(entries, root_seed, administrator=original.administrator,
                                               authorization=authorization)
        self.assertEqual(original.administrator.startup_approvals, 4)
        self.assertEqual(restricted.administrator.startup_approvals, 3)
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-ceiling-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            server_fixture.certificates(directory)
            context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            server = self.start_server(directory, original)
            process = server.process
            credential_file, checkpoint_file = directory / "credentials.json", directory / "checkpoint/current.json"

            def file_state(path):
                metadata = path.stat()
                return (path.read_bytes(), metadata.st_ino, metadata.st_mtime_ns,
                        metadata.st_mode, metadata.st_nlink)

            try:
                server.control("start extension")
                server.control("stop extension")
                alice_cookie = _login(server.origin, context, alice_token)
                bob_cookie = _login(server.origin, context, bob_token)
                left = _WebSocket(server.origin, context, alice_cookie)
                owners.callback(left.close)
                right = _WebSocket(server.origin, context, bob_cookie)
                owners.callback(right.close)
                self.send_and_observe(left, right, alice, "synthetic alice before capability policy", 0)
                self.send_and_observe(right, left, bob, "synthetic bob before capability policy", 0)
                application_before = server.status()["application"]

                # Applying the same deployment ceiling cannot restore a runtime
                # grant. Only the original new user approval may do so.
                server.control("revoke read")
                server.control("apply authorization " + original.administrator.configuration_hash)
                self.assertEqual(server._request("start extension"), "control_rejected permission_denied")
                server.approve("approve extension read", allow=True)
                server.control("start extension")
                server.control("stop extension")

                self.publish_configuration(directory, original, restricted)
                published_state = (file_state(credential_file), file_state(checkpoint_file))
                # Credentials and protected capabilities remain separate owners:
                # session-only application does not pretend to revoke Engine.
                server.control("apply credentials " + restricted.administrator.configuration_hash)
                server.control("start extension")
                server.control("stop extension")
                self.assertEqual(server._request("apply authorization invalid"),
                                 "control_rejected invalid_configuration_hash")
                self.assertEqual(server._request("apply authorization " + original.administrator.configuration_hash),
                                 "control_rejected credential_checkpoint_mismatch")
                server.control("apply authorization " + restricted.administrator.configuration_hash)
                self.assertEqual(server.status()["application"], application_before)
                self.assertEqual(server.status()["extension"]["call_error"], "policy_denied")
                self.assertEqual(server._request("start extension"), "control_rejected policy_denied")
                self.assert_approval_rejected_by_policy(server)
                server.approve("approve extension invoke", allow=True)
                self.assertEqual(server._request("start extension"), "control_rejected policy_denied")
                self.send_and_observe(left, right, alice, "synthetic alice after signed capability revoke", 1)
                self.send_and_observe(right, left, bob, "synthetic bob keeps original session", 1)
                server.control("apply authorization " + restricted.administrator.configuration_hash)
                self.assertEqual(server.metrics()["accepted"], 4)
                self.assertEqual(server.status()["application"], application_before)
                self.publish_configuration(directory, restricted, original,
                                           error="authorization_update_not_restrictive")
                self.assertEqual((file_state(credential_file), file_state(checkpoint_file)), published_state)
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            # Both stale sessions are rejected, while independent credentials
            # remain valid. The new process repeats only the three permitted
            # confirmations and still cannot approve or start the revoked cap.
            restarted = self.start_server(directory, restricted, write_file=False)
            restarted_process = restarted.process
            try:
                self.assert_cookie_rejected(restarted.origin, context, alice_cookie)
                self.assert_cookie_rejected(restarted.origin, context, bob_cookie)
                self.assertEqual(restarted._request("start extension"), "control_rejected policy_denied")
                self.assert_approval_rejected_by_policy(restarted)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                left = _WebSocket(restarted.origin, context, _login(restarted.origin, context, alice_token))
                owners.callback(left.close)
                right = _WebSocket(restarted.origin, context, _login(restarted.origin, context, bob_token))
                owners.callback(right.close)
                self.assertEqual(left.snapshot["view"]["items"], [])
                self.assertEqual(right.snapshot["requestFloor"], 0)
                self.send_and_observe(left, right, alice, "synthetic alice after policy restart", 0)
                self.send_and_observe(right, left, bob, "synthetic bob after policy restart", 0)
                self.assertEqual(restarted.metrics()["accepted"], 2)
                left.close()
                right.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual((file_state(credential_file), file_state(checkpoint_file)), published_state)

    def test_published_policy_applies_to_live_sessions_and_restarts_from_the_same_file(self):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build the current workspace before this real TLS journey")
        alice, bob = "subject:alice", "subject:bob"
        alice_token, bob_token = secrets.token_hex(32), secrets.token_hex(32)
        root_seed = secrets.token_bytes(32)
        original = self.create_configuration([(alice, alice_token), (bob, bob_token)], root_seed)
        revoked = self.create_configuration([(bob, bob_token), (alice, None)], root_seed,
                                            administrator=original.administrator)
        all_revoked = self.create_configuration([(alice, None), (bob, None)], root_seed,
                                                administrator=original.administrator)
        with tempfile.TemporaryDirectory(prefix="ekdys-published-subject-flow-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            credential_file = directory / "credentials.json"
            checkpoint_file = directory / "checkpoint/current.json"
            server_fixture.certificates(directory)
            context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            pending_file = directory / ".unowned-publication.pending"
            pending_file.write_bytes(b"synthetic pending evidence")
            pending_file.chmod(0o600)

            def file_state(path):
                metadata = path.stat()
                return (path.read_bytes(), metadata.st_ino, metadata.st_mtime_ns,
                        metadata.st_mode, metadata.st_nlink)

            pending_before = file_state(pending_file)
            server = self.start_server(directory, original)
            process = server.process

            def policy_command(mode, previous, candidate, expected, error=None):
                # Both pins were retained before touching the target. Neither
                # publication nor reconciliation learns trust from that file.
                with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
                    def exchange(child):
                        if mode in ("publish", "recover"):
                            child.communicate(input=candidate.envelope, timeout=5)
                        else:
                            # An open writer must not prevent reconciliation
                            # from completing; reconciliation never consumes stdin.
                            child.wait(timeout=5)
                    _, code, outlived = run_process_group(
                        [str(SERVER), "--" + mode + "-credentials", str(credential_file),
                         str(checkpoint_file), original.trusted_key, previous.administrator.configuration_hash,
                         candidate.administrator.configuration_hash], exchange,
                        cwd=ROOT, stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
                        env={**os.environ, "EKDYS_SERVER_PORT": "invalid-port"},
                    )
                    output.seek(0)
                    diagnostic.seek(0)
                    stdout, stderr = output.read(257), diagnostic.read(1025)
                self.assertFalse(outlived)
                self.assertEqual(code, 0 if error is None else 1)
                if error is None:
                    self.assertEqual(stdout, (expected + "\n").encode("ascii"))
                    self.assertEqual(stderr, b"")
                else:
                    self.assertEqual(stdout, b"")
                    self.assertEqual(stderr, (error + "\n").encode("ascii"))

            def reconcile(previous, candidate, kind=None, error=None):
                before = file_state(credential_file)
                checkpoint_before = file_state(checkpoint_file)
                matched = previous if kind in ("old", "same") else candidate
                expected = ("configuration_reconciled " + str(kind) + " " +
                            matched.administrator.configuration_hash)
                policy_command("reconcile", previous, candidate, expected, error)
                self.assertEqual(file_state(credential_file), before)
                self.assertEqual(file_state(checkpoint_file), checkpoint_before)
                self.assertEqual(file_state(pending_file), pending_before)

            def publish(previous, candidate, error=None):
                policy_command("publish", previous, candidate,
                               "configuration_published " + candidate.administrator.configuration_hash, error)
                if error is None:
                    kind = ("same" if previous.administrator.configuration_hash ==
                            candidate.administrator.configuration_hash else "new")
                    reconcile(previous, candidate, kind)

            def apply(configuration):
                server.control("apply credentials " + configuration.administrator.configuration_hash)

            def assert_precheck_pending(configuration):
                # The independent command must reject pending before accepting
                # either retained pin; an open stdin must not block precheck.
                with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
                    _, code, outlived = run_process_group(
                        [str(SERVER), "--check-config", str(directory / "server.pem"),
                         str(directory / "server.key"), str(credential_file), str(checkpoint_file),
                         original.trusted_key, configuration.administrator.configuration_hash],
                        lambda child: child.wait(timeout=5), cwd=ROOT, stdin=subprocess.PIPE,
                        stdout=output, stderr=diagnostic,
                        env={**os.environ, "EKDYS_SERVER_PORT": "0"},
                    )
                    output.seek(0)
                    diagnostic.seek(0)
                    self.assertEqual((code, outlived, output.read(257), diagnostic.read(1025)),
                                     (1, False, b"", b"credential_checkpoint_pending\n"))

            def observe_closed(connection):
                connection.stream.settimeout(IO_SECONDS)
                try:
                    remaining = connection.stream.recv(1)
                except ConnectionResetError:
                    pass
                else:
                    self.assertEqual(remaining, b"")
                connection.close()

            try:
                reconcile(original, revoked, "old")
                # This is constructed crash state, without claiming a killed
                # process or power-loss test. Existing transports remain owned.
                self.write_checkpoint(directory, original, candidate=revoked)
                reconcile(original, revoked, error="credential_checkpoint_pending")
                for configuration in (original, revoked):
                    assert_precheck_pending(configuration)
                    self.assertEqual(server._request("apply credentials " +
                                                     configuration.administrator.configuration_hash),
                                     "control_rejected credential_checkpoint_pending")
                self.write_checkpoint(directory, original)
                alice_cookie = _login(server.origin, context, alice_token)
                bob_cookie = _login(server.origin, context, bob_token)
                left = _WebSocket(server.origin, context, alice_cookie)
                owners.callback(left.close)
                right = _WebSocket(server.origin, context, bob_cookie)
                owners.callback(right.close)
                self.send_and_observe(left, right, alice, "synthetic alice before durable publication", 0)
                self.send_and_observe(right, left, bob, "synthetic bob before durable publication", 0)
                original_file = credential_file.stat()
                publish(original, revoked)
                self.assertEqual(credential_file.read_bytes(), revoked.envelope)
                self.assertEqual(credential_file.stat().st_mode & 0o777, 0o600)
                self.assertNotEqual(credential_file.stat().st_ino, original_file.st_ino)
                published = credential_file.stat()
                publish(original, revoked, "credential_checkpoint_mismatch")
                self.assertEqual((credential_file.stat().st_ino, credential_file.stat().st_mtime_ns),
                                 (published.st_ino, published.st_mtime_ns))
                apply(revoked)
                observe_closed(left)
                self.assert_cookie_rejected(server.origin, context, alice_cookie)
                self.assert_credential_rejected(server.origin, context, alice_token)
                self.send_and_observe(right, None, bob, "synthetic bob keeps live session after publication", 1)

                # Publication knows the signed disk snapshot, not a later local
                # revocation. Publishing that same active-Bob policy is valid,
                # but online application must not restore the revoked runtime.
                server.control("revoke credential " + bob)
                observe_closed(right)
                publish(revoked, revoked)
                self.assertEqual(server._request("apply credentials " + revoked.administrator.configuration_hash),
                                 "control_rejected credential_update_not_restrictive")
                publish(revoked, all_revoked)
                apply(all_revoked)
                self.assertEqual(server.metrics()["accepted"], 3)
                status_before = server.status()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            # Recover both durable interruption boundaries with independently
            # retained pins and the original pre-signed candidate, offline.
            self.write_configuration(credential_file, revoked)
            self.write_checkpoint(directory, revoked, candidate=all_revoked)
            for configuration in (revoked, all_revoked):
                assert_precheck_pending(configuration)
            reconcile(revoked, all_revoked, error="credential_checkpoint_pending")
            policy_command("recover", revoked, all_revoked,
                           "configuration_recovered " + all_revoked.administrator.configuration_hash)
            self.assertEqual(credential_file.read_bytes(), all_revoked.envelope)
            recovered_file = file_state(credential_file)
            # Explicit confirmation of ready new preserves the installed file.
            policy_command("recover", revoked, all_revoked,
                           "configuration_recovered " + all_revoked.administrator.configuration_hash)
            self.assertEqual(file_state(credential_file), recovered_file)
            self.write_checkpoint(directory, revoked, candidate=all_revoked)
            assert_precheck_pending(all_revoked)
            policy_command("recover", revoked, all_revoked,
                           "configuration_recovered " + all_revoked.administrator.configuration_hash)
            self.assertEqual(file_state(credential_file), recovered_file)
            self.assertEqual(credential_file.read_bytes(), all_revoked.envelope)
            # Both independently retained earlier pins exclude the actual C
            # snapshot. A failed reconciliation must not advance or repair it.
            reconcile(original, revoked, error="credential_checkpoint_mismatch")
            damaged = json.loads(all_revoked.envelope)
            signature = damaged["signature"]
            damaged["signature"] = ("1" if signature.startswith("0") else "0") + signature[1:]
            credential_file.write_bytes(json.dumps(damaged).encode("utf-8"))
            reconcile(revoked, all_revoked, error="bootstrap_verification_failed")
            # Only this explicit fixture-owner repair restores the known bytes.
            # Capture identity afterwards; reconciliation and restart preserve it.
            credential_file.write_bytes(all_revoked.envelope)
            reconcile(revoked, all_revoked, "new")
            published = credential_file.stat()
            restarted = self.start_server(directory, all_revoked, write_file=False)
            restarted_process = restarted.process
            try:
                for cookie in (alice_cookie, bob_cookie):
                    self.assert_cookie_rejected(restarted.origin, context, cookie)
                for token in (alice_token, bob_token):
                    self.assert_credential_rejected(restarted.origin, context, token)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                self.assert_policy_status(restarted.status(), status_before)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(credential_file.read_bytes(), all_revoked.envelope)
            current = credential_file.stat()
            self.assertEqual((current.st_ino, current.st_mtime_ns), (published.st_ino, published.st_mtime_ns))
            self.assertEqual(file_state(pending_file), pending_before)

    def test_online_signed_policy_rejects_partial_updates_revokes_only_targets_and_survives_restart(self):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build the current workspace before this real TLS journey")
        alice, bob = "subject:alice", "subject:bob"
        alice_token, bob_token, changed_bob_token = [secrets.token_hex(32) for _ in range(3)]
        root_seed = secrets.token_bytes(32)
        original = self.create_configuration([(alice, alice_token), (bob, bob_token)], root_seed)

        def signed(entries):
            return self.create_configuration(entries, root_seed, administrator=original.administrator)

        revoked = signed([(bob, bob_token), (alice, None)])
        all_revoked = signed([(bob, None), (alice, None)])
        changed_credential = signed([(alice, None), (bob, changed_bob_token)])
        changed_subject = signed([(alice, None), ("subject:other", bob_token)])
        changed_administrator = self.create_configuration([(alice, None), (bob, bob_token)], root_seed)
        self.assertNotEqual(changed_administrator.administrator.public_key, original.administrator.public_key)
        for configuration in (revoked, all_revoked, changed_credential, changed_subject):
            self.assertEqual(configuration.trusted_key, original.trusted_key)
            self.assertEqual(configuration.administrator.public_key, original.administrator.public_key)
            self.assertNotEqual(configuration.administrator.configuration_hash,
                                original.administrator.configuration_hash)

        with tempfile.TemporaryDirectory(prefix="ekdys-credential-updates-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            credential_file = directory / "credentials.json"
            server_fixture.certificates(directory)
            context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            server = self.start_server(directory, original)
            process = server.process

            def publish(configuration):
                # This independent test publisher uses a private atomic replace.
                # Its pin was retained from signing, never learned from the file.
                pending = directory / "credentials.pending"
                self.write_configuration(pending, configuration)
                pending.replace(credential_file)
                self.write_checkpoint(directory, configuration)

            def apply(configuration, error=None):
                command = "apply credentials " + configuration.administrator.configuration_hash
                if error is None:
                    server.control(command)
                else:
                    self.assertEqual(server._request(command), "control_rejected " + error)

            def observe_closed(connection):
                # The current server drops a revoked transport without a WS
                # Close handshake. Observe real EOF/reset before our owner closes
                # its local stream; neither observation proves the server's join.
                connection.stream.settimeout(IO_SECONDS)
                try:
                    remaining = connection.stream.recv(1)
                except ConnectionResetError:
                    pass
                else:
                    self.assertEqual(remaining, b"")
                connection.close()

            try:
                alice_cookie = _login(server.origin, context, alice_token)
                bob_cookie = _login(server.origin, context, bob_token)
                left = _WebSocket(server.origin, context, alice_cookie)
                owners.callback(left.close)
                right = _WebSocket(server.origin, context, bob_cookie)
                owners.callback(right.close)
                self.send_and_observe(left, right, alice, "synthetic alice before policy update", 0)
                self.send_and_observe(right, left, bob, "synthetic bob before policy update", 0)
                status_before = server.status()

                publish(revoked)
                self.assertEqual(server._request("apply credentials invalid"),
                                 "control_rejected invalid_configuration_hash")
                apply(original, "credential_checkpoint_mismatch")
                damaged = json.loads(revoked.envelope)
                signature = damaged["signature"]
                damaged["signature"] = ("0" if signature[0] != "0" else "1") + signature[1:]
                credential_file.write_text(json.dumps(damaged), encoding="utf-8")
                apply(revoked, "bootstrap_verification_failed")

                saved = directory / "credentials.saved"
                publish(revoked)
                credential_file.replace(saved)
                apply(revoked, "file_unavailable")
                saved.replace(credential_file)
                credential_file.chmod(0o644)
                apply(revoked, "secret_file_permissions")
                credential_file.chmod(0o600)
                credential_file.replace(saved)
                credential_file.symlink_to(saved.name)
                apply(revoked, "invalid_file")
                credential_file.unlink()
                saved.replace(credential_file)

                # Each candidate first requests Alice's valid revocation. A
                # later mismatch must reject the whole batch, including Alice.
                for configuration, error in (
                    (changed_credential, "credential_update_not_restrictive"),
                    (changed_subject, "credential_subjects_changed"),
                    (changed_administrator, "credential_administrator_changed"),
                ):
                    publish(configuration)
                    apply(configuration, error)
                self.assertEqual(server.status(), status_before)
                self.assertEqual(server.metrics()["accepted"], 2)
                self.send_and_observe(left, right, alice, "synthetic alice after rejected batches", 1)
                self.send_and_observe(right, left, bob, "synthetic bob after rejected batches", 1)

                publish(revoked)
                apply(revoked)
                observe_closed(left)
                self.assert_cookie_rejected(server.origin, context, alice_cookie)
                self.assert_credential_rejected(server.origin, context, alice_token)
                self.send_and_observe(right, None, bob, "synthetic bob keeps original session", 2)
                apply(revoked)
                self.send_and_observe(right, None, bob, "synthetic bob after repeated policy", 3)
                self.assert_policy_status(server.status(), status_before, calls=4)

                publish(original)
                apply(original, "credential_update_not_restrictive")
                self.assert_cookie_rejected(server.origin, context, alice_cookie)
                self.assert_credential_rejected(server.origin, context, alice_token)
                self.send_and_observe(right, None, bob, "synthetic bob after old policy replay", 4)
                self.assertEqual(server.metrics()["accepted"], 7)
                server.control("revoke credential " + bob)
                observe_closed(right)
                publish(revoked)
                apply(revoked, "credential_update_not_restrictive")

                # A signed snapshot must include the earlier runtime revocation;
                # applying Bob's old active hash cannot undo the local decision.
                publish(all_revoked)
                apply(all_revoked)
                apply(all_revoked)
                self.assertEqual(server.metrics()["accepted"], 7)
                self.assert_policy_status(server.status(), status_before, calls=5)
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            # The original independent startup pin refuses the published bytes.
            self.assert_rollback_rejected(directory, all_revoked, original)
            self.assertEqual(credential_file.read_bytes(), all_revoked.envelope)
            published_file = credential_file.stat()
            restarted = self.start_server(directory, all_revoked, write_file=False)
            restarted_process = restarted.process
            try:
                for cookie in (alice_cookie, bob_cookie):
                    self.assert_cookie_rejected(restarted.origin, context, cookie)
                for token in (alice_token, bob_token):
                    self.assert_credential_rejected(restarted.origin, context, token)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                self.assert_policy_status(restarted.status(), status_before)
                restarted.control("apply credentials " + all_revoked.administrator.configuration_hash)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(credential_file.read_bytes(), all_revoked.envelope)
            restarted_file = credential_file.stat()
            self.assertEqual((restarted_file.st_ino, restarted_file.st_mtime_ns),
                             (published_file.st_ino, published_file.st_mtime_ns))

    def test_signed_credential_revocation_survives_same_configuration_restart_until_explicit_rotation(self):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build the current workspace before this real TLS journey")
        alice, bob = "subject:alice", "subject:bob"
        alice_token, bob_token, next_alice_token = [secrets.token_hex(32) for _ in range(3)]
        root_seed = secrets.token_bytes(32)
        original = self.create_configuration([(bob, bob_token), (alice, alice_token)], root_seed)
        revoked = self.create_configuration([(alice, None), (bob, bob_token)], root_seed)
        restored = self.create_configuration([(bob, bob_token), (alice, next_alice_token)], root_seed)
        for current in (revoked, restored):
            self.assertEqual(original.trusted_key, current.trusted_key)
            self.assertNotEqual(original.administrator.public_key, current.administrator.public_key)
        self.assertEqual(len({configuration.administrator.configuration_hash
                              for configuration in (original, revoked, restored)}), 3)
        self.assertNotEqual(revoked.administrator.public_key, restored.administrator.public_key)
        with tempfile.TemporaryDirectory(prefix="ekdys-subject-flow-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            server_fixture.certificates(directory)
            context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            server = self.start_server(directory, original)
            process = server.process
            try:
                alice_cookie = _login(server.origin, context, alice_token)
                bob_cookie = _login(server.origin, context, bob_token)
                left = _WebSocket(server.origin, context, alice_cookie)
                owners.callback(left.close)
                right = _WebSocket(server.origin, context, bob_cookie)
                owners.callback(right.close)
                self.assertEqual(left.snapshot["requestFloor"], 0)
                self.assertEqual(right.snapshot["requestFloor"], 0)
                self.send_and_observe(left, right, alice, "synthetic alice before revoke", 0)
                self.assertEqual(right.snapshot["requestFloor"], 0)
                self.send_and_observe(right, left, bob, "synthetic bob before revoke", 0)
                self.assertEqual(left.snapshot["requestFloor"], 1)
                before_forgery = left.snapshot
                left.send({"version": 1, "kind": "input", "id": 2,
                           "revision": left.snapshot["revision"], "inputRevision": left.snapshot["inputRevision"],
                           "action": "send", "value": "synthetic forged identity", "source": bob})
                forged = left.read_json()
                self.assertEqual((forged["status"], forged["code"]), ("rejected", "invalid_input"))
                self.assertEqual(left.receive_snapshot(), before_forgery)
                accepted = server.metrics()["accepted"]
                self.assertEqual(accepted, 2)
                for command in ("revoke session 1", "revoke credential 2",
                                "revoke session subject:missing", "revoke credential subject:missing"):
                    with self.assertRaisesRegex(RuntimeError, "^server_control_rejected$"):
                        server.control(command)
                self.assertEqual(server.metrics()["accepted"], accepted)
                self.send_and_observe(left, right, alice, "synthetic alice after invalid target", 1)
                self.assertEqual(right.snapshot["requestFloor"], 1)

                # This is a new ordinary accept window, not a relaxed server limit.
                time.sleep(1.05)
                server.control("revoke session " + alice)
                left.close()
                self.assert_cookie_rejected(server.origin, context, alice_cookie)
                self.send_and_observe(right, None, bob, "synthetic bob survives alice revoke", 1)
                replacement_cookie = _login(server.origin, context, alice_token)
                left = _WebSocket(server.origin, context, replacement_cookie)
                owners.callback(left.close)
                self.assertEqual(left.snapshot["requestFloor"], 2)
                self.assertEqual(left.snapshot["view"], right.snapshot["view"])
                self.send_and_observe(left, right, alice, "synthetic alice explicitly restored", 2)
                server.control("revoke credential " + alice)
                left.close()
                self.assert_cookie_rejected(server.origin, context, replacement_cookie)
                self.assert_credential_rejected(server.origin, context, alice_token)
                self.send_and_observe(right, None, bob, "synthetic bob after credential revoke", 2)
                self.assertEqual(server.metrics()["accepted"], 6)
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            self.assert_rollback_rejected(directory, original, revoked)

            # The external signer publishes Alice's explicit null and a new pin;
            # the runtime revoke above did not write either material. Reordering
            # entries preserves Bob's stable ID and independently usable secret.
            current = self.start_server(directory, revoked)
            current_process = current.process
            try:
                for cookie in (alice_cookie, replacement_cookie, bob_cookie):
                    self.assert_cookie_rejected(current.origin, context, cookie)
                self.assert_credential_rejected(current.origin, context, alice_token)
                current_bob_cookie = _login(current.origin, context, bob_token)
                current_right = _WebSocket(current.origin, context, current_bob_cookie)
                owners.callback(current_right.close)
                self.assertEqual(current_right.snapshot["requestFloor"], 0)
                self.assertEqual(current_right.snapshot["view"]["items"], [])
                self.send_and_observe(current_right, None, bob, "synthetic bob with alice disabled", 0)
                self.assertEqual(current.metrics()["accepted"], 1)
                current_right.close()
                current.shutdown()
            finally:
                current.close()
            self.assert_stopped(current, current_process)
            credential_file = directory / "credentials.json"
            self.assertEqual(credential_file.read_bytes(), revoked.envelope)
            revoked_file = credential_file.stat()

            # Reuse the exact signed bytes, pin and administrator seed. A fresh
            # challenge and approvals do not reactivate the absent verifier;
            # this restart does not rewrite or replace the existing file.
            restarted = self.start_server(directory, revoked, write_file=False)
            restarted_process = restarted.process
            try:
                for cookie in (alice_cookie, replacement_cookie, bob_cookie, current_bob_cookie):
                    self.assert_cookie_rejected(restarted.origin, context, cookie)
                self.assert_credential_rejected(restarted.origin, context, alice_token)
                restarted_bob_cookie = _login(restarted.origin, context, bob_token)
                restarted_right = _WebSocket(restarted.origin, context, restarted_bob_cookie)
                owners.callback(restarted_right.close)
                self.assertEqual(restarted_right.snapshot["requestFloor"], 0)
                self.assertEqual(restarted_right.snapshot["view"]["items"], [])
                self.send_and_observe(restarted_right, None, bob, "synthetic bob after revoked restart", 0)
                self.assertEqual(restarted.metrics()["accepted"], 1)
                restarted_right.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(credential_file.read_bytes(), revoked.envelope)
            restarted_file = credential_file.stat()
            self.assertEqual((restarted_file.st_ino, restarted_file.st_mtime_ns),
                             (revoked_file.st_ino, revoked_file.st_mtime_ns))

            # Only a separately signed current policy explicitly restores Alice
            # with a fresh verifier; the prior policy is no longer admitted.
            self.assert_rollback_rejected(directory, revoked, restored)
            recovered = self.start_server(directory, restored)
            recovery_process = recovered.process
            try:
                for cookie in (alice_cookie, replacement_cookie, bob_cookie,
                               current_bob_cookie, restarted_bob_cookie):
                    self.assert_cookie_rejected(recovered.origin, context, cookie)
                self.assert_credential_rejected(recovered.origin, context, alice_token)
                # Keep the ordinary eight-accept window unchanged for all prior
                # stale material checks and the four fresh TLS connections.
                time.sleep(1.05)
                new_alice_cookie = _login(recovered.origin, context, next_alice_token)
                new_bob_cookie = _login(recovered.origin, context, bob_token)
                new_left = _WebSocket(recovered.origin, context, new_alice_cookie)
                owners.callback(new_left.close)
                new_right = _WebSocket(recovered.origin, context, new_bob_cookie)
                owners.callback(new_right.close)
                self.assertEqual(new_left.snapshot["requestFloor"], 0)
                self.assertEqual(new_right.snapshot["requestFloor"], 0)
                self.assertEqual(new_left.snapshot["view"]["items"], [])
                self.send_and_observe(new_left, new_right, alice, "synthetic alice after explicit restoration", 0)
                self.send_and_observe(new_right, new_left, bob, "synthetic bob after stable identity reorder", 0)
                self.assertEqual(recovered.metrics()["accepted"], 2)
                new_left.close()
                new_right.close()
                recovered.shutdown()
            finally:
                recovered.close()
            self.assert_stopped(recovered, recovery_process)


if __name__ == "__main__":
    unittest.main()
