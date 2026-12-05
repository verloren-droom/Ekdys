"""Trusted provider refusal, unchanged files, then fresh authorized business."""
from contextlib import ExitStack
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
import unittest
from unittest import mock

from scripts.tests import provider_exchange
from scripts.tests import test_startup_credentials as credentials


durable = credentials.durable


class ProviderExchangeFailureTests(unittest.TestCase):
    def test_signer_failure_erases_response_and_message_and_propagates_the_same_error(self):
        borrowed = []
        failure = RuntimeError("synthetic_signer_failure")
        template = b"EKDYSKEY" + bytes(56) + b"\x7d" * 32 + bytes(96)

        def observe_buffer(value):
            buffer = bytearray(value)
            borrowed.append(memoryview(buffer))
            return buffer

        def fail_signing(_message):
            self.assertTrue(any(borrowed[0][64:96]))
            raise failure

        try:
            with mock.patch.object(provider_exchange, "bytearray", side_effect=observe_buffer, create=True), \
                    mock.patch.object(provider_exchange.provider_signing, "sign", side_effect=fail_signing):
                with self.assertRaises(RuntimeError) as raised:
                    provider_exchange.bind(template, bytes(32))
            self.assertIs(raised.exception, failure)
            self.assertEqual([len(buffer) for buffer in borrowed], [192, 160])
            for buffer in borrowed:
                self.assertFalse(any(buffer))
        finally:
            for buffer in borrowed:
                buffer.release()


@unittest.skipUnless(os.name == "posix", "provider handoff requires private POSIX files and pipes")
class StartupProviderFlowTests(durable._AuthorizationStateFixture):
    # Share setup operations without rediscovering another class's journeys.
    credentials_directory = staticmethod(credentials.StartupCredentialsFlowTests.credentials_directory)
    protected_files = credentials.StartupCredentialsFlowTests.protected_files
    seal_arguments = staticmethod(credentials.StartupCredentialsFlowTests.seal_arguments)
    seal_credentials = credentials.StartupCredentialsFlowTests.seal_credentials
    credentials_arguments = staticmethod(credentials.StartupCredentialsFlowTests.credentials_arguments)
    check_credentials = credentials.StartupCredentialsFlowTests.check_credentials
    start_credentials_server = credentials.StartupCredentialsFlowTests.start_credentials_server

    def test_provider_refusals_preserve_the_selected_snapshot_and_ready_supply_still_requires_new_host_approval(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-provider-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            wrapping_key, deployment = secrets.token_bytes(32), secrets.token_hex(16)
            snapshot = self.credentials_directory(directory) / "startup.enc"
            snapshot_hash = self.seal_credentials(
                directory, state, snapshot, deployment, configuration, state_id,
                state_hash, wrapping_key, data_key,
            )
            self.check_credentials(directory, state, snapshot, snapshot_hash, deployment, wrapping_key)
            earlier_nonce = provider_exchange.captured_challenge(self.last_command_stdout)
            self.assertIsNotNone(earlier_nonce)
            protected = self.protected_files(directory, state)
            retained = self.file_state(snapshot)
            arguments = self.credentials_arguments(directory, state, snapshot, snapshot_hash, deployment)
            other_deployment = ((int(deployment, 16) ^ 1) or 2).to_bytes(16, "big").hex()
            old_pin = (int(snapshot_hash, 16) ^ 1).to_bytes(32, "big").hex()

            cases = [
                ("locked", snapshot_hash, deployment, 1, 2, "startup_provider_locked"),
                ("missing", snapshot_hash, deployment, 1, 3, "startup_provider_missing"),
                ("unavailable", snapshot_hash, deployment, 1, 4, "startup_provider_unavailable"),
                ("storage purpose", snapshot_hash, deployment, 2, 1, "startup_provider_purpose"),
                ("recovery purpose", snapshot_hash, deployment, 5, 1, "startup_provider_purpose"),
                ("other deployment", snapshot_hash, other_deployment, 1, 1, "startup_provider_deployment"),
                ("old current pin", old_pin, deployment, 1, 1, "startup_provider_mismatch"),
            ]
            for name, provider_pin, provider_deployment, purpose, status, error in cases:
                with self.subTest(provider=name):
                    response = credentials.provider_response(
                        provider_pin, provider_deployment, wrapping_key, purpose=purpose, status=status,
                    )
                    try:
                        output = self.command(arguments, response, error=error)
                    finally:
                        response[:] = bytes(len(response))
                    self.assertEqual(output, credentials.PROMPT)
                    self.assertEqual(self.protected_files(directory, state), protected)
                    self.assertEqual(self.file_state(snapshot), retained)

            # A fixed public key must authenticate even a response whose
            # deployment, pin, root and live challenge otherwise all match.
            replacement_arguments = provider_exchange.arguments(arguments)
            replacement_arguments[2] = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
            template = credentials.provider_response(snapshot_hash, deployment, wrapping_key)
            try:
                self.assertEqual(self.command(replacement_arguments, template,
                                              error="startup_provider_signature"), credentials.PROMPT)
                replay = provider_exchange.bind(template, earlier_nonce)
                try:
                    self.assertEqual(self.command(arguments, lambda _nonce: replay,
                                                  error="startup_provider_challenge"), credentials.PROMPT)
                finally:
                    replay[:] = bytes(len(replay))

                # Two simultaneously waiting real processes cannot accept each
                # other's freshly signed response, even for the same selection.
                selected = provider_exchange.arguments(arguments)
                with tempfile.TemporaryFile() as first_output, tempfile.TemporaryFile() as second_output, \
                        tempfile.TemporaryFile() as first_error, tempfile.TemporaryFile() as second_error:
                    deadline = time.monotonic() + 5

                    def first_exchange(first):
                        first_nonce = provider_exchange.wait_challenge(first, first_output, deadline, 4096)
                        self.assertIsNotNone(first_nonce)

                        def second_exchange(second):
                            second_nonce = provider_exchange.wait_challenge(second, second_output, deadline, 4096)
                            self.assertIsNotNone(second_nonce)
                            self.assertNotEqual(first_nonce, second_nonce)
                            first_response = provider_exchange.bind(template, second_nonce)
                            second_response = provider_exchange.bind(template, first_nonce)
                            try:
                                first.communicate(input=first_response, timeout=max(0, deadline - time.monotonic()))
                                second.communicate(input=second_response, timeout=max(0, deadline - time.monotonic()))
                            finally:
                                first_response[:] = bytes(len(first_response))
                                second_response[:] = bytes(len(second_response))

                        _, code, outlived = durable.subjects.run_process_group(
                            [str(durable.SERVER), *selected], second_exchange, cwd=durable.ROOT,
                            stdin=subprocess.PIPE, stdout=second_output, stderr=second_error,
                        )
                        self.assertEqual((code, outlived), (1, False))

                    _, code, outlived = durable.subjects.run_process_group(
                        [str(durable.SERVER), *selected], first_exchange, cwd=durable.ROOT,
                        stdin=subprocess.PIPE, stdout=first_output, stderr=first_error,
                    )
                    self.assertEqual((code, outlived), (1, False))
                    for output, diagnostic in ((first_output, first_error), (second_output, second_error)):
                        output.seek(0)
                        diagnostic.seek(0)
                        self.assertEqual(provider_exchange.normalized(output.read(4097)), credentials.PROMPT)
                        self.assertEqual(diagnostic.read(1025), b"startup_provider_challenge\n")
            finally:
                template[:] = bytes(len(template))
            self.assertEqual(self.protected_files(directory, state), protected)
            self.assertEqual(self.file_state(snapshot), retained)

            # The former raw32 input must fail explicitly, without selecting a
            # fallback key, creating a new snapshot, or opening the service.
            self.assertEqual(self.command(arguments, wrapping_key,
                                          error="invalid_startup_provider_response"), credentials.PROMPT)
            self.assertEqual(self.protected_files(directory, state), protected)
            self.assertEqual(self.file_state(snapshot), retained)
            self.check_credentials(directory, state, snapshot, snapshot_hash, deployment, wrapping_key)

            server = self.start_credentials_server(
                directory, configuration, state, state_hash, snapshot, snapshot_hash, deployment, wrapping_key,
            )
            process = server.process
            try:
                self.assert_locked(server)
                self.assertEqual(server.metrics()["application_execution"]["count"], 0)
                self.unlock(server, state_hash, state)
                self.assertEqual(server._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(server)
                _, left = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                _, right = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic after provider unlock and new consent", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic peer after provider unlock", 0)
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            self.assertEqual(self.file_state(snapshot), retained)
