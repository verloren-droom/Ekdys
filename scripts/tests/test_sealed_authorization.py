"""Encrypted administrator policy through real publication, TLS and fresh startup."""
from contextlib import ExitStack
from dataclasses import replace
import hashlib
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import tempfile
import unittest

from scripts.ekdys_tools import server_client
from scripts.tests import provider_exchange
from scripts.tests import test_subjects as subjects


server_fixture = subjects.server_fixture
ROOT, SERVER, WORKER = subjects.ROOT, subjects.SERVER, subjects.WORKER


class _SealedServerProcess(server_fixture.ServerProcess):
    """Supply a synthetic key only after this child's exact request."""
    def __init__(self, *arguments, authorization_key, **options):
        self.authorization_key = authorization_key
        try:
            super().__init__(*arguments, **options)
        finally:
            del self.authorization_key

    def authenticate_control(self, server, administrator):
        if self.line(timeout=5) != "authorization_key_required":
            raise RuntimeError("sealed_authorization_key_request_invalid")
        self.process.stdin.write(self.authorization_key)
        self.process.stdin.flush()
        super().authenticate_control(server, administrator)


@unittest.skipUnless(os.name == "posix", "trusted key input requires anonymous POSIX pipes")
class SealedAuthorizationFlowTests(unittest.TestCase):
    create_configuration = subjects.SubjectFlowTests.create_configuration
    write_configuration = staticmethod(subjects.SubjectFlowTests.write_configuration)
    write_checkpoint = staticmethod(subjects.SubjectFlowTests.write_checkpoint)
    assert_stopped = subjects.SubjectFlowTests.assert_stopped
    assert_cookie_rejected = subjects.SubjectFlowTests.assert_cookie_rejected
    send_and_observe = subjects.SubjectFlowTests.send_and_observe
    assert_approval_rejected_by_policy = subjects.SubjectFlowTests.assert_approval_rejected_by_policy

    def command(self, arguments, request, *, error=None, output_limit=4096):
        """A single existing owner bounds and reaps this command and its pipes."""
        arguments = provider_exchange.arguments(arguments)
        with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
            def exchange(process):
                provider_exchange.communicate(process, request, output,
                                              protected="--startup-provider" in arguments,
                                              output_limit=output_limit)
            _, code, outlived = subjects.run_process_group(
                [str(SERVER), *arguments], exchange, cwd=ROOT,
                stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
            )
            output.seek(0)
            diagnostic.seek(0)
            captured, stderr = output.read(output_limit + 1), diagnostic.read(1025)
            self.last_command_stdout = captured
            stdout = provider_exchange.normalized(captured)
        self.assertFalse(outlived)
        self.assertLessEqual(len(captured), output_limit)
        self.assertLessEqual(len(stderr), 1024)
        self.assertEqual(code, 0 if error is None else 1)
        if error is None:
            self.assertEqual(stderr, b"")
        else:
            self.assertEqual(stderr, (error + "\n").encode("ascii"))
        return stdout

    def seal_configuration(self, plain, root_seed, key, revision):
        """Retain the plaintext choice and expected digest before touching the live file."""
        source_payload = json.loads(plain.envelope)["payload"].encode("utf-8")
        stdout = self.command([
            "--seal-authorization", plain.trusted_key, str(revision),
        ], key + source_payload)
        prefix = b"sealed_authorization "
        self.assertTrue(stdout.startswith(prefix))
        self.assertTrue(stdout.endswith(b"\n"))
        self.assertEqual(stdout.count(b"\n"), 1)
        sealed = stdout[len(prefix):-1].decode("ascii")
        self.assertTrue(server_fixture._lower_hex(sealed, 2144))
        self.assertNotIn(key, stdout)
        payload = json.loads(json.loads(plain.envelope)["payload"])
        payload["authorization"] = {"sealed": sealed}
        encoded = json.dumps(payload, separators=(",", ":"))
        proof = server_fixture._sign_payload(
            SERVER, "--sign-bootstrap", root_seed, encoded,
            server_fixture.MAX_BOOTSTRAP_PAYLOAD_BYTES, "bootstrap_signing_failed",
        )
        control = replace(plain.administrator,
                          configuration_hash=hashlib.sha256(encoded.encode("utf-8")).hexdigest())
        envelope = json.dumps({"payload": encoded, "signature": proof["signature"]}).encode("utf-8")
        self.assertNotIn(key, envelope)
        self.assertNotIn(b"host.event.read", envelope)
        return subjects._StartupConfiguration(plain.tokens, proof["publicKey"], control, envelope)

    def start_server(self, directory, configuration, key, *, write_file=True):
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
        server = _SealedServerProcess(
            SERVER, WORKER, directory, authorization_key=key,
            bootstrap_credentials=(configuration.tokens, configuration.trusted_key, configuration.administrator),
        )
        self.addCleanup(server.close)
        server.control("stop extension")
        return server

    def publish(self, directory, previous, candidate, key, *, mode="--publish-authorization", error=None):
        request = candidate.envelope if mode == "--publish-credentials" else key + candidate.envelope
        stdout = self.command([
            mode, str(directory / "credentials.json"), str(directory / "checkpoint/current.json"),
            previous.trusted_key, previous.administrator.configuration_hash,
            candidate.administrator.configuration_hash,
        ], request, error=error)
        self.assertNotIn(key, stdout)
        if error is None:
            self.assertEqual(stdout, ("configuration_published " +
                                     candidate.administrator.configuration_hash + "\n").encode("ascii"))
        else:
            self.assertEqual(stdout, b"")

    @staticmethod
    def file_state(path):
        metadata = path.stat()
        return (path.read_bytes(), metadata.st_ino, metadata.st_mtime_ns,
                metadata.st_mode, metadata.st_nlink)

    def test_encrypted_restriction_uses_original_host_keeps_sessions_and_survives_same_file_restart(self):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build current workspace before this real TLS journey")
        alice, bob = "subject:alice", "subject:bob"
        alice_token, bob_token = secrets.token_hex(32), secrets.token_hex(32)
        entries = [(alice, alice_token), (bob, bob_token)]
        root_seed, key = secrets.token_bytes(32), secrets.token_bytes(32)
        original_plain = self.create_configuration(entries, root_seed)
        authorization = server_fixture.reference_authorization()
        authorization[1]["capabilities"].remove("host.event.read")
        restricted_plain = self.create_configuration(
            entries, root_seed, administrator=original_plain.administrator, authorization=authorization,
        )
        with tempfile.TemporaryDirectory(prefix="ekdys-sealed-authorization-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            original = self.seal_configuration(original_plain, root_seed, key, 1)
            restricted = self.seal_configuration(restricted_plain, root_seed, key, 2)
            server_fixture.certificates(directory)
            context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            server = self.start_server(directory, original, key)
            process = server.process
            configuration_file = directory / "credentials.json"
            checkpoint_file = directory / "checkpoint/current.json"
            try:
                alice_cookie = server_client.login(server.origin, context, alice_token)
                bob_cookie = server_client.login(server.origin, context, bob_token)
                left = server_client.WebSocket(server.origin, context, alice_cookie)
                owners.callback(left.close)
                right = server_client.WebSocket(server.origin, context, bob_cookie)
                owners.callback(right.close)
                self.send_and_observe(left, right, alice, "synthetic before encrypted restriction", 0)
                self.send_and_observe(right, left, bob, "synthetic peer before encrypted restriction", 0)
                application_before = server.status()["application"]
                before = (self.file_state(configuration_file), self.file_state(checkpoint_file))

                # A credentials-only publication cannot infer a restriction
                # from changed ciphertext and must not start a transaction.
                self.publish(directory, original, restricted, key,
                             mode="--publish-credentials", error="authorization_key_required")
                self.assertEqual((self.file_state(configuration_file), self.file_state(checkpoint_file)), before)
                self.publish(directory, original, restricted, key)
                published = (self.file_state(configuration_file), self.file_state(checkpoint_file))
                server.control("apply authorization " + restricted.administrator.configuration_hash)
                self.assertEqual(server.status()["application"], application_before)
                self.assertEqual(server.status()["extension"]["call_error"], "policy_denied")
                self.assertEqual(server._request("start extension"), "control_rejected policy_denied")
                self.assert_approval_rejected_by_policy(server)
                self.send_and_observe(left, right, alice, "synthetic after encrypted restriction", 1)
                self.send_and_observe(right, left, bob, "synthetic peer keeps original session", 1)
                self.assertEqual(server.metrics()["accepted"], 4)
                self.assertEqual(server.status()["application"], application_before)
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            # The exact encrypted file and independently retained current pin
            # reach a new Host. Only three fresh confirmations are supplied.
            self.assertEqual(restricted.administrator.startup_approvals, 3)
            restarted = self.start_server(directory, restricted, key, write_file=False)
            restarted_process = restarted.process
            try:
                self.assert_cookie_rejected(restarted.origin, context, alice_cookie)
                self.assert_cookie_rejected(restarted.origin, context, bob_cookie)
                self.assertEqual(restarted._request("start extension"), "control_rejected policy_denied")
                self.assert_approval_rejected_by_policy(restarted)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                left = server_client.WebSocket(restarted.origin, context,
                                          server_client.login(restarted.origin, context, alice_token))
                owners.callback(left.close)
                right = server_client.WebSocket(restarted.origin, context,
                                           server_client.login(restarted.origin, context, bob_token))
                owners.callback(right.close)
                self.assertEqual(left.snapshot["view"]["items"], [])
                self.send_and_observe(left, right, alice, "synthetic after encrypted policy restart", 0)
                self.send_and_observe(right, left, bob, "synthetic peer after encrypted policy restart", 0)
                self.assertEqual(restarted.metrics()["accepted"], 2)
                left.close()
                right.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual((self.file_state(configuration_file), self.file_state(checkpoint_file)), published)

    def test_wrong_key_refuses_before_control_or_worker_and_correct_key_recovers_without_rewriting(self):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build current workspace before this real key journey")
        root_seed, key = secrets.token_bytes(32), secrets.token_bytes(32)
        entries = [("subject:alice", secrets.token_hex(32)), ("subject:bob", secrets.token_hex(32))]
        plain = self.create_configuration(entries, root_seed)
        with tempfile.TemporaryDirectory(prefix="ekdys-sealed-key-refusal-") as temporary:
            directory = Path(temporary)
            configuration = self.seal_configuration(plain, root_seed, key, 1)
            server_fixture.certificates(directory)
            path = directory / "credentials.json"
            checkpoint = directory / "checkpoint/current.json"
            self.write_configuration(path, configuration)
            self.write_checkpoint(directory, configuration)
            before = self.file_state(path), self.file_state(checkpoint)
            arguments = [
                "--check-config", str(directory / "server.pem"), str(directory / "server.key"),
                str(path), str(checkpoint), configuration.trusted_key,
                configuration.administrator.configuration_hash,
            ]
            for invalid_key in (key[:31], key + b"\x00"):
                with self.subTest(key_bytes=len(invalid_key)):
                    stdout = self.command(arguments, invalid_key, error="invalid_authorization_key")
                    self.assertEqual(stdout, b"authorization_key_required\n")
                    self.assertEqual((self.file_state(path), self.file_state(checkpoint)), before)

            # Public parameter validation must finish without waiting for or
            # accepting a secret. No empty/missing key can mask these errors.
            for root, revision, error in (
                ("invalid-root", "1", "invalid_bootstrap_key"),
                (configuration.trusted_key, "0", "authorization_revision_invalid"),
            ):
                with self.subTest(root_valid=root == configuration.trusted_key, revision=revision):
                    stdout = self.command(["--seal-authorization", root, revision], b"", error=error)
                    self.assertEqual(stdout, b"")
                    self.assertEqual((self.file_state(path), self.file_state(checkpoint)), before)

            wrong_key = bytes([key[0] ^ 1]) + key[1:]
            serve_arguments = ["--serve", *arguments[1:], str(WORKER),
                               str(server_fixture.REFERENCE_APPLICATION_PACKAGE),
                               str(server_fixture.REFERENCE_EXTENSION_PACKAGE)]
            stdout = self.command(serve_arguments, wrong_key, error="authorization_integrity")
            self.assertEqual(stdout, b"authorization_key_required\n")
            self.assertNotIn(key, stdout)
            self.assertEqual((self.file_state(path), self.file_state(checkpoint)), before)
            stdout = self.command(arguments, key)
            self.assertEqual(stdout, b"authorization_key_required\nconfig_ok\n")
            self.assertEqual((self.file_state(path), self.file_state(checkpoint)), before)
            server = self.start_server(directory, configuration, key, write_file=False)
            process = server.process
            try:
                self.assertIsNone(server.status()["application"]["call_error"])
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            self.assertEqual((self.file_state(path), self.file_state(checkpoint)), before)
