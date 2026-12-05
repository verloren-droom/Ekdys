"""Encrypted startup handoff through real owners, files, consent and TLS/WSS."""
from contextlib import ExitStack
from dataclasses import replace
import fcntl
import hashlib
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts.tests import provider_exchange
from scripts.tests import provider_signing
from scripts.tests import test_authorization_state as durable


server_fixture = durable.server_fixture
PROMPT = b"startup_provider_required\n"


def provider_response(credentials_hash, deployment, wrapping_key, *, purpose=1, status=1):
    """Unsigned template; its owner binds and signs the child's fresh challenge."""
    response = bytearray(b"EKDYSKEY")
    response.extend((purpose, status))
    response.extend(bytes(6))
    response.extend(bytes.fromhex(deployment))
    response.extend(bytes.fromhex(credentials_hash) if status == 1 else bytes(32))
    response.extend(wrapping_key if status == 1 else bytes(32))
    response.extend(bytes(96))
    return response


class _StartupCredentialsServerProcess(durable._DurableServerProcess):
    """The controller supplies its independently retained selection and key."""
    def __init__(self, *arguments, wrapping_key, **options):
        _, credentials_hash, deployment = options["startup_credentials"]
        self.provider_response = provider_response(credentials_hash, deployment, wrapping_key)
        try:
            # The inherited durable controller tracks current state and ACKs.
            # Its direct authorization-key handshake is deliberately replaced.
            super().__init__(*arguments, authorization_key=None,
                             startup_provider_key=provider_signing.public_key(), **options)
        finally:
            self.provider_response[:] = bytes(len(self.provider_response))
            del self.provider_response

    def authenticate_control(self, server, administrator):
        if self.line(timeout=5) != "startup_provider_required":
            raise RuntimeError("startup_provider_request_invalid")
        nonce = provider_exchange.challenge(self.line(timeout=5))
        response = provider_exchange.bind(self.provider_response, nonce)
        try:
            self.process.stdin.write(response)
            self.process.stdin.flush()
        finally:
            response[:] = bytes(len(response))
        server_fixture.ServerProcess.authenticate_control(self, server, administrator)


@unittest.skipUnless(os.name == "posix", "startup handoff requires private POSIX files and pipes")
class StartupCredentialsFlowTests(durable._AuthorizationStateFixture):
    @staticmethod
    def credentials_directory(directory):
        path = directory / "custody"
        path.mkdir(mode=0o700)
        return path

    def protected_files(self, directory, state):
        return tuple(self.file_state(path) for path in (
            directory / "credentials.json", directory / "checkpoint/current.json", state,
        ))

    @staticmethod
    def seal_arguments(credentials, deployment, configuration, state_id, state_hash):
        return ["--seal-startup-credentials", str(credentials), deployment, configuration.trusted_key,
                configuration.administrator.configuration_hash, state_id, state_hash]

    def seal_credentials(self, directory, state, credentials, deployment, configuration,
                      state_id, state_hash, wrapping_key, data_key, *, error=None):
        before = self.protected_files(directory, state)
        output = self.command(self.seal_arguments(
            credentials, deployment, configuration, state_id, state_hash,
        ), wrapping_key + data_key, error=error)
        self.assertEqual(self.protected_files(directory, state), before)
        if error is not None:
            self.assertEqual(output, b"")
            return None
        encoded = credentials.read_bytes()
        self.assertEqual(len(encoded), 608)
        self.assertTrue(server_fixture._lower_hex(encoded.decode("ascii"), 608))
        credentials_hash = hashlib.sha256(encoded).hexdigest()
        self.assertEqual(output, ("startup_credentials_sealed " + credentials_hash + "\n").encode("ascii"))
        self.assertEqual(credentials.stat().st_mode & 0o777, 0o600)
        self.assertEqual(credentials.stat().st_nlink, 1)
        for secret in (wrapping_key, data_key):
            self.assertFalse(secret in encoded or secret.hex().encode("ascii") in encoded,
                             "startup_credentials_contains_secret")
        self.assertNotIn(configuration.trusted_key.encode("ascii"), encoded)
        self.assertNotIn(state_hash.encode("ascii"), encoded)
        return credentials_hash

    @staticmethod
    def credentials_arguments(directory, state, credentials, credentials_hash, deployment, *, check=True):
        arguments = ["--check-config" if check else "--serve", "--startup-credentials",
                     str(credentials), credentials_hash, deployment, str(state),
                     str(directory / "server.pem"), str(directory / "server.key"),
                     str(directory / "credentials.json"), str(directory / "checkpoint/current.json")]
        if not check:
            arguments.extend([str(durable.WORKER), str(server_fixture.REFERENCE_APPLICATION_PACKAGE),
                              str(server_fixture.REFERENCE_EXTENSION_PACKAGE)])
        return arguments

    def check_credentials(self, directory, state, credentials, credentials_hash, deployment,
                       wrapping_key, *, error=None, prompt=True):
        before = self.protected_files(directory, state)
        retained = None if not credentials.is_file() or credentials.is_symlink() else self.file_state(credentials)
        # Invalid public arguments are rejected before input is requested.
        if server_fixture._lower_hex(credentials_hash, 64) and server_fixture._lower_hex(deployment, 32):
            request = provider_response(credentials_hash, deployment, wrapping_key)
        else:
            request = bytearray(wrapping_key)
        try:
            output = self.command(self.credentials_arguments(
                directory, state, credentials, credentials_hash, deployment,
            ), request, error=error)
        finally:
            request[:] = bytes(len(request))
        self.assertEqual(output, (PROMPT if prompt else b"") + (b"config_ok\n" if error is None else b""))
        self.assertEqual(self.protected_files(directory, state), before)
        if retained is not None:
            self.assertEqual(self.file_state(credentials), retained)

    def start_credentials_server(self, directory, configuration, state, state_hash,
                              credentials, credentials_hash, deployment, wrapping_key, *, diagnostic=None):
        administrator = replace(configuration.administrator, startup_approvals=0)
        create = subprocess.Popen

        def capture(arguments, *positional, **options):
            if arguments[:2] == [str(durable.SERVER.resolve()), "--serve"]:
                self.assertEqual(arguments[2:4], ["--startup-provider", provider_signing.public_key()])
                self.assertEqual(arguments[4:9], ["--startup-credentials", str(credentials), credentials_hash,
                                                deployment, str(state)])
                self.assertNotIn(configuration.trusted_key, arguments)
                self.assertNotIn(configuration.administrator.configuration_hash, arguments)
                self.assertNotIn(state_hash, arguments)
                if diagnostic is not None:
                    options["stderr"] = diagnostic
            return create(arguments, *positional, **options)

        with patch.object(server_fixture.subprocess, "Popen", side_effect=capture):
            server = _StartupCredentialsServerProcess(
                durable.SERVER, durable.WORKER, directory, wrapping_key=wrapping_key,
                authorization_state=(state, state_hash), startup_credentials=(credentials, credentials_hash, deployment),
                bootstrap_credentials=(configuration.tokens, configuration.trusted_key, administrator),
            )
        self.addCleanup(server.close)
        return server

    def test_prospective_handoff_is_retained_before_ack_and_only_explicit_recovery_allows_fresh_business(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-handoff-") as temporary, \
                tempfile.TemporaryFile() as diagnostic, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, initial_hash = self.fixture(directory)
            wrapping_key, deployment = secrets.token_bytes(32), secrets.token_hex(16)
            custody = self.credentials_directory(directory)
            initial = custody / "initial.enc"
            initial_credentials_hash = self.seal_credentials(
                directory, state, initial, deployment, configuration, state_id, initial_hash, wrapping_key, data_key,
            )
            self.check_credentials(directory, state, initial, initial_credentials_hash, deployment, wrapping_key)
            context = self.tls_context(directory)
            server = self.start_credentials_server(
                directory, configuration, state, initial_hash, initial, initial_credentials_hash,
                deployment, wrapping_key, diagnostic=diagnostic,
            )
            process = server.process
            try:
                self.assert_locked(server)
                self.unlock(server, initial_hash, state)
                self.approve_and_start(server)
                alice_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                bob_cookie, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before protected handoff", 0)
                previous = custody / "previous.enc"
                previous_hash = self.seal_credentials(
                    directory, state, previous, deployment, configuration, state_id,
                    server.state_hash, wrapping_key, data_key,
                )
                current_before = self.protected_files(directory, state)
                decision = server.prepare_approval("approve extension read", allow=True)
                prospective = custody / "prospective.enc"
                prospective_hash = self.seal_credentials(
                    directory, state, prospective, deployment, configuration, state_id,
                    decision.proposed_hash, wrapping_key, data_key,
                )
                prospective_file = self.file_state(prospective)
                # Both ciphertext candidate and selected new startup reference
                # are retained before the actual controller would ACK.
                server.retain(decision)
                self.assertEqual(self.protected_files(directory, state), current_before)
                left.close()
                right.close()
                process.stdin.close()
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 1)
            finally:
                server.close()
            self.assertFalse(server.reader.is_alive())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"authorization_state_unconfirmed\n")
            self.assertEqual(self.protected_files(directory, state), current_before)
            self.check_credentials(directory, state, previous, prospective_hash, deployment, wrapping_key,
                                error="startup_credentials_mismatch")
            self.check_credentials(directory, state, prospective, prospective_hash, deployment, wrapping_key,
                                error="authorization_state_mismatch")
            self.recover(directory, configuration, state, data_key, decision)
            recovered = self.protected_files(directory, state)
            self.recover(directory, configuration, state, data_key, decision)
            self.assertEqual(self.protected_files(directory, state), recovered)
            self.check_credentials(directory, state, previous, previous_hash, deployment, wrapping_key,
                                error="authorization_state_mismatch")
            self.check_credentials(directory, state, prospective, prospective_hash, deployment, wrapping_key)
            self.assertEqual(self.file_state(prospective), prospective_file)

            restarted = self.start_credentials_server(
                directory, configuration, state, decision.proposed_hash, prospective, prospective_hash,
                deployment, wrapping_key,
            )
            restarted_process = restarted.process
            try:
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                for cookie in (alice_cookie, bob_cookie):
                    self.assert_cookie_rejected(restarted.origin, context, cookie)
                self.approve_and_start(restarted)
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[1])
                self.assertEqual(fresh.snapshot["requestFloor"], 0)
                self.send_and_observe(fresh, None, "subject:bob", "synthetic after protected handoff recovery", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(prospective), prospective_file)

    def test_wrong_credentials_unsafe_locations_and_competing_owners_preserve_current_then_fresh_business_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-handoff-refusals-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, initial_hash = self.fixture(directory)
            wrapping_key, deployment = secrets.token_bytes(32), secrets.token_hex(16)
            custody = self.credentials_directory(directory)
            initial = custody / "initial.enc"
            initial_credentials_hash = self.seal_credentials(
                directory, state, initial, deployment, configuration, state_id, initial_hash, wrapping_key, data_key,
            )
            context = self.tls_context(directory)
            server = self.start_credentials_server(directory, configuration, state, initial_hash, initial,
                                                initial_credentials_hash, deployment, wrapping_key)
            process = server.process
            current = custody / "current.enc"
            try:
                self.unlock(server, initial_hash, state)
                self.approve_and_start(server)
                _, left = self.open_subject(owners, server, context, configuration.tokens[0])
                self.send_and_observe(left, None, "subject:alice", "synthetic before handoff refusals", 0)
                state_hash = server.state_hash
                credentials_hash = self.seal_credentials(
                    directory, state, current, deployment, configuration, state_id, state_hash, wrapping_key, data_key,
                )
                self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                    error="authorization_state_busy")
                self.send_and_observe(left, None, "subject:alice", "synthetic after live handoff busy", 1)
                left.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            retained = self.file_state(current)
            wrong_key = bytes([wrapping_key[0] ^ 1]) + wrapping_key[1:]
            other_deployment = ((int(deployment, 16) ^ 1) or 2).to_bytes(16, "big").hex()
            self.check_credentials(directory, state, current, credentials_hash, deployment, wrong_key,
                                error="startup_credentials_integrity")
            self.check_credentials(directory, state, current, credentials_hash, other_deployment, wrapping_key,
                                error="startup_credentials_integrity")
            self.check_credentials(directory, state, current, "0" * 64, deployment, wrapping_key,
                                error="startup_credentials_mismatch")
            for supplied_key in (wrapping_key[:31], wrapping_key + b"\x00"):
                self.check_credentials(directory, state, current, credentials_hash, deployment, supplied_key,
                                    error="invalid_startup_provider_response")
            self.check_credentials(directory, state, current, "invalid", deployment, b"",
                                error="invalid_startup_credentials_hash", prompt=False)
            self.check_credentials(directory, state, current, credentials_hash, "0" * 32, b"",
                                error="invalid_startup_credentials_deployment", prompt=False)

            foreign_state = custody / "foreign-state.enc"
            foreign_state_id = ((int(state_id, 16) ^ 1) or 2).to_bytes(16, "big").hex()
            foreign_hash = self.seal_credentials(
                directory, state, foreign_state, deployment, configuration, foreign_state_id,
                state_hash, wrapping_key, data_key,
            )
            self.check_credentials(directory, state, foreign_state, foreign_hash, deployment, wrapping_key,
                                error="startup_credentials_state_mismatch")
            wrong_data_key = bytes([data_key[0] ^ 1]) + data_key[1:]
            foreign_key = custody / "foreign-key.enc"
            foreign_key_hash = self.seal_credentials(
                directory, state, foreign_key, deployment, configuration, state_id,
                state_hash, wrapping_key, wrong_data_key,
            )
            self.check_credentials(directory, state, foreign_key, foreign_key_hash, deployment, wrapping_key,
                                error="authorization_state_integrity")

            encoded = retained[0]
            changed = (b"0" if encoded[80:81] != b"0" else b"1")
            current.write_bytes(encoded[:80] + changed + encoded[81:])
            corrupted = self.file_state(current)
            self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                error="startup_credentials_mismatch")
            self.check_credentials(directory, state, current, hashlib.sha256(corrupted[0]).hexdigest(),
                                deployment, wrapping_key, error="startup_credentials_integrity")
            current.write_bytes(encoded)
            current.chmod(0o644)
            try:
                self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                    error="startup_credentials_permissions")
            finally:
                current.chmod(0o600)
            saved = current.with_name("saved.enc")
            current.rename(saved)
            self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                error="startup_credentials_unavailable")
            current.symlink_to(saved)
            self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                error="startup_credentials_invalid_target")
            current.unlink()
            saved.rename(current)
            linked = custody / "linked.enc"
            os.link(current, linked)
            try:
                self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                    error="startup_credentials_invalid_target")
            finally:
                linked.unlink()
            alias = directory / "custody-link"
            alias.symlink_to(custody, target_is_directory=True)
            self.check_credentials(directory, state, alias / current.name, credentials_hash, deployment, b"",
                                error="startup_credentials_invalid_target", prompt=False)
            alias.unlink()
            for parent in (directory, state.parent, directory / "checkpoint"):
                self.check_credentials(directory, state, parent / "credentials.enc", credentials_hash, deployment, b"",
                                    error="startup_credentials_invalid_target", prompt=False)
            descriptor = os.open(custody, os.O_RDONLY)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key,
                                    error="startup_credentials_busy")
            finally:
                os.close(descriptor)
            self.check_credentials(directory, state, current, credentials_hash, deployment, wrapping_key)

            restarted = self.start_credentials_server(directory, configuration, state, state_hash, current,
                                                   credentials_hash, deployment, wrapping_key)
            restarted_process = restarted.process
            try:
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(restarted)
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[1])
                self.send_and_observe(fresh, None, "subject:bob", "synthetic after corrected startup credentials", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

    def test_seal_repeat_preserves_exact_file_and_unknown_output_requires_explicit_confirmation(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-handoff-confirmation-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, initial_hash = self.fixture(directory)
            wrapping_key, deployment = secrets.token_bytes(32), secrets.token_hex(16)
            custody = self.credentials_directory(directory)
            credentials = custody / "startup.enc"
            credentials_hash = self.seal_credentials(
                directory, state, credentials, deployment, configuration, state_id, initial_hash, wrapping_key, data_key,
            )
            retained = self.file_state(credentials)
            self.assertEqual(self.seal_credentials(
                directory, state, credentials, deployment, configuration, state_id, initial_hash, wrapping_key, data_key,
            ), credentials_hash)
            self.assertEqual(self.file_state(credentials), retained)
            different_key = bytes([data_key[0] ^ 1]) + data_key[1:]
            for changed_state, changed_key in (("0" * 64, data_key), (initial_hash, different_key)):
                self.seal_credentials(directory, state, credentials, deployment, configuration, state_id,
                                   changed_state, wrapping_key, changed_key, error="startup_credentials_exists")
                self.assertEqual(self.file_state(credentials), retained)
            wrong_wrap = bytes([wrapping_key[0] ^ 1]) + wrapping_key[1:]
            self.seal_credentials(directory, state, credentials, deployment, configuration, state_id,
                               initial_hash, wrong_wrap, data_key, error="startup_credentials_integrity")
            self.assertEqual(self.file_state(credentials), retained)
            invalid = custody / "invalid-input.enc"
            arguments = self.seal_arguments(invalid, deployment, configuration, state_id, initial_hash)
            for request in (wrapping_key + data_key[:31], wrapping_key + data_key + b"\x00"):
                self.assertEqual(self.command(arguments, request, error="invalid_authorization_key"), b"")
                self.assertFalse(invalid.exists())

            unknown = custody / "unknown-output.enc"
            protected = self.protected_files(directory, state)
            self.broken_output(self.seal_arguments(
                unknown, deployment, configuration, state_id, initial_hash,
            ), wrapping_key + data_key, "startup_credentials_unknown")
            self.assertEqual(self.protected_files(directory, state), protected)
            installed = self.file_state(unknown)
            unknown_hash = self.seal_credentials(
                directory, state, unknown, deployment, configuration, state_id, initial_hash, wrapping_key, data_key,
            )
            self.assertEqual(self.file_state(unknown), installed)
            self.check_credentials(directory, state, unknown, unknown_hash, deployment, wrapping_key)
            server = self.start_credentials_server(directory, configuration, state, initial_hash, unknown,
                                                unknown_hash, deployment, wrapping_key)
            process = server.process
            try:
                self.assert_locked(server)
                self.unlock(server, initial_hash, state)
                self.approve_and_start(server)
                _, fresh = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after explicit seal confirmation", 0)
                fresh.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            self.assertEqual(self.file_state(credentials), retained)
            self.assertEqual(self.file_state(unknown), installed)
            self.assertEqual(sorted(item.name for item in custody.iterdir()), [credentials.name, unknown.name])

    def test_recovery_receipt_survives_lost_startup_and_unknown_output_without_creating_new_credentials(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-recovery-verification-") as temporary:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            wrapping_key = bytearray(secrets.token_bytes(32))
            recovery_root = bytearray(secrets.token_bytes(32))
            deployment = secrets.token_hex(16)
            source = self.credentials_directory(directory) / "startup.enc"
            recovery_directory = directory / "recovery"
            recovery_directory.mkdir(mode=0o700)
            recovery = recovery_directory / "recovery.enc"
            restored_directory = directory / "restored"
            restored_directory.mkdir(mode=0o700)
            response = None
            try:
                source_hash = self.seal_credentials(
                    directory, state, source, deployment, configuration, state_id,
                    state_hash, wrapping_key, data_key,
                )
                source_before = self.file_state(source)
                preparation = provider_response(source_hash, deployment, wrapping_key, purpose=4)
                preparation.extend(recovery_root)
                try:
                    prepared = self.command([
                        "--prepare-startup-recovery", str(source), source_hash, deployment, str(recovery),
                    ], preparation)
                finally:
                    preparation[:] = bytes(len(preparation))
                recovery_hash = hashlib.sha256(recovery.read_bytes()).hexdigest()
                self.assertEqual(prepared, f"startup_recovery_prepared {recovery_hash}\n".encode("ascii"))
                self.assertEqual(self.file_state(source), source_before)

                source.unlink()
                wrapping_key[:] = bytes(len(wrapping_key))
                retained = [(path, self.file_state(path)) for path in directory.rglob("*") if path.is_file()]
                entries = sorted(path.relative_to(directory) for path in directory.rglob("*"))

                def assert_retained():
                    for path, before in retained:
                        self.assertEqual(self.file_state(path), before)
                    self.assertEqual(sorted(path.relative_to(directory) for path in directory.rglob("*")), entries)
                    self.assertFalse(source.exists())
                    self.assertEqual(list(restored_directory.iterdir()), [])

                def challenge(output):
                    lines = [line for line in output.splitlines() if line.startswith(provider_exchange.REQUEST)]
                    self.assertEqual(len(lines), 1)
                    request = provider_exchange.request_bytes(lines[0])
                    self.assertEqual(request[8], 5)
                    self.assertEqual(request[16:48].hex(), recovery_hash)
                    self.assertEqual(request[48:80], hashlib.sha256(bytes.fromhex(deployment)).digest())
                    return request[80:112]

                arguments = ["--verify-startup-recovery", "--startup-provider", provider_signing.public_key(),
                             str(recovery), recovery_hash, deployment]
                response = provider_response(recovery_hash, deployment, recovery_root, purpose=5)
                self.assertEqual(len(response), 192)
                receipt = f"startup_recovery_verified {recovery_hash}\n".encode("ascii")
                # command supplies one signed 192-byte frame and closes stdin;
                # short frames and any byte after it must fail before a receipt.
                self.assertEqual(self.command(arguments, response), receipt)
                first_nonce = challenge(self.last_command_stdout)
                assert_retained()
                for length in (191, 193):
                    malformed = bytearray(response[:length])
                    if length == 193:
                        malformed.append(0)
                    try:
                        self.assertEqual(self.command(arguments, malformed,
                                                      error="invalid_startup_provider_response"), b"")
                    finally:
                        malformed[:] = bytes(len(malformed))
                    assert_retained()

                wrong_root = bytearray(recovery_root)
                wrong_root[0] ^= 1
                wrong_response = provider_response(recovery_hash, deployment, wrong_root, purpose=5)
                try:
                    self.assertEqual(self.command(arguments, wrong_response,
                                                  error="startup_credentials_integrity"), b"")
                finally:
                    wrong_response[:] = bytes(len(wrong_response))
                    wrong_root[:] = bytes(len(wrong_root))
                assert_retained()
                wrong_trust = arguments.copy()
                wrong_trust[2] = ("0" if arguments[2][0] != "0" else "1") + arguments[2][1:]
                self.assertEqual(self.command(wrong_trust, response, error="startup_provider_signature"), b"")
                assert_retained()

                self.broken_output(arguments, response, "startup_credentials_unknown")
                unknown_nonce = challenge(self.last_broken_stdout)
                assert_retained()
                self.assertEqual(self.command(arguments, response), receipt)
                confirmed_nonce = challenge(self.last_command_stdout)
                self.assertEqual(len({first_nonce, unknown_nonce, confirmed_nonce}), 3)
                assert_retained()
            finally:
                wrapping_key[:] = bytes(len(wrapping_key))
                recovery_root[:] = bytes(len(recovery_root))
                if response is not None:
                    response[:] = bytes(len(response))
