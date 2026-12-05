"""Explicit startup-key replacement through real files, owners and TLS/WSS."""
from contextlib import ExitStack
import fcntl
import hashlib
import os
from pathlib import Path
import secrets
import tempfile
import unittest

from scripts.tests import provider_exchange
from scripts.tests import test_startup_credentials as credentials


durable = credentials.durable
server_fixture = credentials.server_fixture


@unittest.skipUnless(os.name == "posix", "startup-key replacement requires private POSIX files and pipes")
class StartupRewrapFlowTests(durable._AuthorizationStateFixture):
    # Borrow only fixture operations. Inheriting the original journey class
    # would silently execute its tests a second time during discovery.
    credentials_directory = staticmethod(credentials.StartupCredentialsFlowTests.credentials_directory)
    protected_files = credentials.StartupCredentialsFlowTests.protected_files
    seal_arguments = staticmethod(credentials.StartupCredentialsFlowTests.seal_arguments)
    seal_credentials = credentials.StartupCredentialsFlowTests.seal_credentials
    credentials_arguments = staticmethod(credentials.StartupCredentialsFlowTests.credentials_arguments)
    check_credentials = credentials.StartupCredentialsFlowTests.check_credentials
    start_credentials_server = credentials.StartupCredentialsFlowTests.start_credentials_server

    @staticmethod
    def rewrap_arguments(source, source_hash, deployment, destination):
        return ["--rewrap-startup-credentials", str(source), source_hash, deployment, str(destination)]

    @staticmethod
    def replacement_directory(directory):
        path = directory / "replacement"
        path.mkdir(mode=0o700)
        return path

    def rewrap_credentials(self, directory, state, source, source_hash, deployment,
                        destination, old_key, new_key, *, error=None):
        protected = self.protected_files(directory, state)
        source_before = self.file_state(source)
        destination_before = self.file_state(destination) if destination.is_file() else None
        request = credentials.provider_response(source_hash, deployment, old_key, purpose=4)
        request.extend(new_key)
        try:
            output = self.command(self.rewrap_arguments(source, source_hash, deployment, destination),
                                  request, error=error)
        finally:
            request[:] = bytes(len(request))
        self.assertEqual(self.file_state(source), source_before)
        self.assertEqual(self.protected_files(directory, state), protected)
        if error is not None:
            self.assertEqual(output, b"")
            if destination_before is not None:
                self.assertEqual(self.file_state(destination), destination_before)
            else:
                self.assertFalse(destination.exists())
            return None
        encoded = destination.read_bytes()
        self.assertEqual(len(encoded), 608)
        self.assertTrue(server_fixture._lower_hex(encoded.decode("ascii"), 608))
        credentials_hash = hashlib.sha256(encoded).hexdigest()
        self.assertEqual(output, ("startup_credentials_rewrapped " + credentials_hash + "\n").encode("ascii"))
        self.assertEqual(destination.stat().st_mode & 0o777, 0o600)
        self.assertEqual(destination.stat().st_nlink, 1)
        for key in (old_key, new_key):
            self.assertFalse(key in encoded or key.hex().encode("ascii") in encoded,
                             "replacement_credentials_contains_key")
        if destination_before is not None:
            self.assertEqual(self.file_state(destination), destination_before)
        return credentials_hash

    def test_replacement_preserves_old_credentials_and_requires_fresh_grants_after_real_business_restart(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-key-replacement-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, initial_hash = self.fixture(directory)
            old_key, new_key, deployment = secrets.token_bytes(32), secrets.token_bytes(32), secrets.token_hex(16)
            custody = self.credentials_directory(directory)
            initial = custody / "initial.enc"
            initial_credentials_hash = self.seal_credentials(
                directory, state, initial, deployment, configuration, state_id, initial_hash, old_key, data_key,
            )
            context = self.tls_context(directory)
            server = self.start_credentials_server(directory, configuration, state, initial_hash, initial,
                                                initial_credentials_hash, deployment, old_key)
            process = server.process
            source = custody / "current.enc"
            try:
                self.assert_locked(server)
                self.unlock(server, initial_hash, state)
                self.approve_and_start(server)
                alice_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                bob_cookie, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before startup-key replacement", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic peer before startup-key replacement", 0)
                state_hash = server.state_hash
                source_hash = self.seal_credentials(
                    directory, state, source, deployment, configuration, state_id, state_hash, old_key, data_key,
                )
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            source_before = self.file_state(source)
            protected = self.protected_files(directory, state)
            destination = self.replacement_directory(directory) / "current.enc"
            replacement_hash = self.rewrap_credentials(directory, state, source, source_hash, deployment,
                                                     destination, old_key, new_key)
            replacement_before = self.file_state(destination)
            self.assertNotEqual(source_hash, replacement_hash)
            self.assertEqual(self.rewrap_credentials(directory, state, source, source_hash, deployment,
                                                 destination, old_key, new_key), replacement_hash)
            self.check_credentials(directory, state, destination, replacement_hash, deployment, old_key,
                                error="startup_credentials_integrity")
            self.check_credentials(directory, state, source, source_hash, deployment, new_key,
                                error="startup_credentials_integrity")
            # Rewrapping protects the same data key. Keeping the old package
            # and old wrapping key still works: this is not compromise revocation.
            self.check_credentials(directory, state, source, source_hash, deployment, old_key)
            self.check_credentials(directory, state, destination, replacement_hash, deployment, new_key)
            self.assertEqual(self.protected_files(directory, state), protected)

            restarted = self.start_credentials_server(directory, configuration, state, state_hash, destination,
                                                   replacement_hash, deployment, new_key)
            restarted_process = restarted.process
            try:
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                for cookie in (alice_cookie, bob_cookie):
                    self.assert_cookie_rejected(restarted.origin, context, cookie)
                self.approve_and_start(restarted)
                _, fresh_left = self.open_subject(owners, restarted, context, configuration.tokens[0])
                _, fresh_right = self.open_subject(owners, restarted, context, configuration.tokens[1])
                self.assertEqual(fresh_left.snapshot["requestFloor"], 0)
                self.assertEqual(fresh_right.snapshot["requestFloor"], 0)
                self.send_and_observe(fresh_left, fresh_right, "subject:alice", "synthetic after startup-key replacement", 0)
                self.send_and_observe(fresh_right, fresh_left, "subject:bob", "synthetic peer after startup-key replacement", 0)
                fresh_left.close()
                fresh_right.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(source), source_before)
            self.assertEqual(self.file_state(destination), replacement_before)

    def test_wrong_sources_keys_and_competing_directory_owners_preserve_both_credentials_then_recover(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-key-refusals-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            old_key, new_key, deployment = secrets.token_bytes(32), secrets.token_bytes(32), secrets.token_hex(16)
            source = self.credentials_directory(directory) / "current.enc"
            source_hash = self.seal_credentials(
                directory, state, source, deployment, configuration, state_id, state_hash, old_key, data_key,
            )
            destination = self.replacement_directory(directory) / "current.enc"
            replacement_hash = self.rewrap_credentials(directory, state, source, source_hash, deployment,
                                                     destination, old_key, new_key)
            source_before, destination_before = self.file_state(source), self.file_state(destination)
            wrong_key = bytes([old_key[0] ^ 1]) + old_key[1:]
            other_deployment = ((int(deployment, 16) ^ 1) or 2).to_bytes(16, "big").hex()
            for source_pin, binding, old, new, error in (
                ("0" * 64, deployment, old_key, new_key, "startup_credentials_mismatch"),
                (source_hash, other_deployment, old_key, new_key, "startup_credentials_integrity"),
                (source_hash, deployment, wrong_key, new_key, "startup_credentials_integrity"),
                (source_hash, deployment, old_key, old_key, "startup_credentials_key_unchanged"),
                (source_hash, deployment, old_key, data_key, "startup_credentials_key_reuse"),
            ):
                self.rewrap_credentials(directory, state, source, source_pin, binding, destination,
                                     old, new, error=error)
            arguments = self.rewrap_arguments(source, source_hash, deployment, destination)
            for replacement in (new_key[:31], new_key + b"\x00"):
                request = credentials.provider_response(source_hash, deployment, old_key, purpose=4)
                request.extend(replacement)
                try:
                    self.assertEqual(self.command(arguments, request, error="invalid_authorization_key"), b"")
                finally:
                    request[:] = bytes(len(request))
            with tempfile.TemporaryFile() as empty_input, tempfile.TemporaryFile() as output, \
                    tempfile.TemporaryFile() as diagnostic:
                _, code, outlived = durable.subjects.run_process_group(
                    [str(durable.SERVER), *provider_exchange.arguments(arguments)], lambda child: child.wait(timeout=5),
                    cwd=durable.ROOT, stdin=empty_input, stdout=output, stderr=diagnostic,
                )
                output.seek(0)
                diagnostic.seek(0)
                self.assertEqual((code, outlived, provider_exchange.normalized(output.read(257)), diagnostic.read(1025)),
                                 (1, False, b"", b"startup_provider_requires_pipe\n"))
            for parent in (source.parent, destination.parent):
                descriptor = os.open(parent, os.O_RDONLY)
                try:
                    fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    self.rewrap_credentials(directory, state, source, source_hash, deployment, destination,
                                         old_key, new_key, error="startup_credentials_busy")
                finally:
                    os.close(descriptor)
            self.rewrap_credentials(directory, state, source, source_hash, deployment, source.parent / "same-owner.enc",
                                 old_key, new_key, error="startup_credentials_invalid_target")
            alias = directory / "custody-alias"
            alias.symlink_to(source.parent, target_is_directory=True)
            try:
                self.rewrap_credentials(directory, state, source, source_hash, deployment, alias / "current.enc",
                                     old_key, new_key, error="startup_credentials_invalid_target")
            finally:
                alias.unlink()
            linked = destination.parent / "linked.enc"
            os.link(destination, linked)
            try:
                self.rewrap_credentials(directory, state, source, source_hash, deployment, destination,
                                     old_key, new_key, error="startup_credentials_invalid_target")
            finally:
                linked.unlink()
            unsafe = destination.parent / "unsafe.enc"
            unsafe.symlink_to(destination)
            try:
                self.rewrap_credentials(directory, state, source, source_hash, deployment, unsafe,
                                     old_key, new_key, error="startup_credentials_invalid_target")
                self.assertTrue(unsafe.is_symlink())
            finally:
                unsafe.unlink()
            self.assertEqual(self.file_state(source), source_before)
            self.assertEqual(self.file_state(destination), destination_before)
            self.assertEqual(self.rewrap_credentials(directory, state, source, source_hash, deployment,
                                                 destination, old_key, new_key), replacement_hash)
            self.check_credentials(directory, state, destination, replacement_hash, deployment, new_key)
            server = self.start_credentials_server(directory, configuration, state, state_hash, destination,
                                                replacement_hash, deployment, new_key)
            process = server.process
            try:
                self.assert_locked(server)
                self.unlock(server, state_hash, state)
                self.approve_and_start(server)
                _, fresh = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[1])
                self.send_and_observe(fresh, None, "subject:bob", "synthetic after startup-key refusals", 0)
                fresh.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

    def test_unknown_output_requires_authenticated_same_source_confirmation_without_overwriting_third_content(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-startup-key-confirmation-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            old_key, new_key, deployment = secrets.token_bytes(32), secrets.token_bytes(32), secrets.token_hex(16)
            source = self.credentials_directory(directory) / "current.enc"
            source_hash = self.seal_credentials(
                directory, state, source, deployment, configuration, state_id, state_hash, old_key, data_key,
            )
            destination = self.replacement_directory(directory) / "current.enc"
            protected = self.protected_files(directory, state)
            source_before = self.file_state(source)
            request = credentials.provider_response(source_hash, deployment, old_key, purpose=4)
            request.extend(new_key)
            try:
                self.broken_output(self.rewrap_arguments(source, source_hash, deployment, destination),
                                   request, "startup_credentials_unknown")
            finally:
                request[:] = bytes(len(request))
            installed = self.file_state(destination)
            self.assertEqual(self.file_state(source), source_before)
            self.assertEqual(self.protected_files(directory, state), protected)
            replacement_hash = self.rewrap_credentials(directory, state, source, source_hash, deployment,
                                                     destination, old_key, new_key)
            self.assertEqual(self.file_state(destination), installed)
            saved = source.with_name("retained.enc")
            source.rename(saved)
            try:
                request = credentials.provider_response(source_hash, deployment, old_key, purpose=4)
                request.extend(new_key)
                try:
                    self.assertEqual(self.command(self.rewrap_arguments(source, source_hash, deployment, destination),
                                                  request, error="startup_credentials_unavailable"), b"")
                finally:
                    request[:] = bytes(len(request))
                self.assertEqual(self.file_state(destination), installed)
            finally:
                saved.rename(source)
            different = source.parent / "different.enc"
            different_hash = self.seal_credentials(
                directory, state, different, deployment, configuration, state_id, "0" * 64, old_key, data_key,
            )
            self.rewrap_credentials(directory, state, different, different_hash, deployment, destination,
                                 old_key, new_key, error="startup_credentials_exists")
            wrong_new = bytes([new_key[0] ^ 1]) + new_key[1:]
            self.rewrap_credentials(directory, state, source, source_hash, deployment, destination,
                                 old_key, wrong_new, error="startup_credentials_integrity")
            self.assertEqual(self.rewrap_credentials(directory, state, source, source_hash, deployment,
                                                 destination, old_key, new_key), replacement_hash)
            self.assertEqual(self.file_state(destination), installed)
            self.check_credentials(directory, state, destination, replacement_hash, deployment, new_key)
            server = self.start_credentials_server(directory, configuration, state, state_hash, destination,
                                                replacement_hash, deployment, new_key)
            process = server.process
            try:
                self.assert_locked(server)
                self.unlock(server, state_hash, state)
                self.approve_and_start(server)
                _, fresh = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after explicit replacement confirmation", 0)
                fresh.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            self.assertEqual(self.file_state(source), source_before)
            self.assertEqual(self.file_state(destination), installed)
            self.assertEqual(sorted(item.name for item in destination.parent.iterdir()), [destination.name])
