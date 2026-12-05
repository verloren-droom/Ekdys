"""Verified archive transfer and source release through real CLI and TLS/WSS."""
from contextlib import ExitStack
import fcntl
import hashlib
import os
from pathlib import Path
import tempfile
import unittest

from scripts.tests import test_authorization_state as durable


@unittest.skipUnless(os.name == "posix", "archive transfer requires private POSIX files and pipes")
class ArchiveTransferFlowTests(durable._AuthorizationStateFixture):
    @staticmethod
    def destination_directory(directory):
        destination = directory / "retained"
        destination.mkdir(mode=0o700)
        return destination

    def transfer_arguments(self, directory, configuration, path, state_hash, archive_hash, source, destination):
        return self.state_command(
            directory, configuration, "--transfer-authorization-archive", path,
            state_hash, archive_hash, str(source), str(destination),
        )

    def transfer(self, directory, configuration, path, state_hash, archive_hash,
                 source, destination, key, revision, count, *, error=None):
        protected = (path, directory / "credentials.json", directory / "checkpoint/current.json")
        before = tuple(self.file_state(item) for item in protected)
        output = self.command(self.transfer_arguments(
            directory, configuration, path, state_hash, archive_hash, source, destination,
        ), key, error=error)
        self.assertEqual(tuple(self.file_state(item) for item in protected), before)
        if error is not None:
            self.assertEqual(output, b"")
            return
        self.assertEqual(output, f"authorization_archive_transferred {revision} {count} {archive_hash}\n".encode("ascii"))
        self.assertFalse(source.exists())
        self.assertEqual(hashlib.sha256(destination.read_bytes()).hexdigest(), archive_hash)
        self.assertEqual(len(destination.read_bytes()), 2144)
        self.assertEqual(destination.stat().st_mode & 0o777, 0o600)
        self.assertEqual(destination.stat().st_nlink, 1)

    def archive_current(self, directory, configuration, path, state_hash, archive, key, count):
        output = self.command(self.state_command(
            directory, configuration, "--archive-authorization-state", path, state_hash, str(archive),
        ), key)
        self.assertEqual(output, f"authorization_state_archived {count + 1} {count} {state_hash}\n".encode("ascii"))
        self.assertEqual(archive.read_bytes(), path.read_bytes())

    def test_recent_rotation_archive_moves_after_stop_and_only_the_explicit_new_path_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-archive-transfer-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            source = self.archive_directory(directory) / "segment.enc"
            destination = self.destination_directory(directory) / "segment.enc"
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before archive transfer", 0)
                self.fill_history(server, path)
                full_hash = server.state_hash
                before_status, before_metrics = server.status(), server.metrics()
                self.transfer(directory, configuration, path, full_hash, full_hash,
                              source, destination, key, 257, 256, error="authorization_state_busy")
                self.assertFalse(source.exists())
                self.assertFalse(destination.exists())
                self.assertEqual(server.status(), before_status)
                self.assertEqual(server.metrics(), before_metrics)
                self.send_and_observe(right, left, "subject:bob", "synthetic after live transfer refusal", 0)
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            decision = self.prepare_rotation(directory, configuration, path, full_hash, source, key)
            archived = source.read_bytes()
            self.commit_rotation(directory, configuration, path, source, key, decision)
            current = self.file_state(path)
            self.transfer(directory, configuration, path, decision.proposed_hash, full_hash,
                          source, destination, key, 257, 256)
            retained = self.file_state(destination)
            self.assertEqual(destination.read_bytes(), archived)
            self.assertEqual(self.file_state(path), current)
            self.transfer(directory, configuration, path, decision.proposed_hash, full_hash,
                          source, destination, key, 257, 256)
            self.assertEqual(self.file_state(destination), retained, "repeat confirmation must not rewrite the retained copy")
            self.commit_rotation(directory, configuration, path, source, key, decision,
                                 error="authorization_archive_unavailable")
            self.assertEqual(self.file_state(path), current)
            self.commit_rotation(directory, configuration, path, destination, key, decision)
            self.assertEqual(self.file_state(path), current)
            self.assertEqual(self.file_state(destination), retained)

            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, 0, 257, full_hash)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_cookie_rejected(restarted.origin, context, cookie)
                self.approve_and_start(restarted)
                self.assert_audit(restarted, 1, 257, full_hash)
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after retained archive confirmation", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(destination), retained)
            self.assertEqual(list(source.parent.iterdir()), [])
            self.assertEqual(sorted(item.name for item in destination.parent.iterdir()), [destination.name])

    def test_refused_material_locations_and_destination_preserve_the_source_then_fresh_business_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-archive-transfer-refusals-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, root_seed, _, path, initial_hash = self.fixture(directory)
            source = self.archive_directory(directory) / "history.enc"
            destination = self.destination_directory(directory) / "history.enc"
            self.archive_current(directory, configuration, path, initial_hash, source, key, 0)
            original = self.file_state(source)
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                _, websocket = self.open_subject(owners, server, context, configuration.tokens[0])
                self.send_and_observe(websocket, None, "subject:alice", "synthetic before transfer refusals", 0)
                state_hash = server.state_hash
                websocket.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            def refused(*, error, selected_key=key, selected_state_hash=state_hash,
                        selected_archive_hash=initial_hash, selected_source=source, selected_destination=destination):
                self.transfer(directory, configuration, path, selected_state_hash, selected_archive_hash,
                              selected_source, selected_destination, selected_key, 1, 0, error=error)

            for invalid_key in (key[:31], key + b"\x00"):
                refused(error="invalid_authorization_key", selected_key=invalid_key)
            wrong_key = bytes([key[0] ^ 1]) + key[1:]
            refused(error="authorization_state_integrity", selected_key=wrong_key)
            refused(error="authorization_state_mismatch", selected_state_hash="0" * 64)
            refused(error="authorization_state_mismatch", selected_archive_hash="0" * 64)
            self.assertEqual(self.file_state(source), original)
            self.assertFalse(destination.exists())

            # Public identities and unsafe directories must fail before key input.
            for parent in (source.parent, path.parent, directory, directory / "checkpoint"):
                with self.subTest(destination_directory=parent.name):
                    refused(error="authorization_archive_invalid_target", selected_key=b"",
                            selected_destination=parent / "retained.enc")
            alias = directory / "source-link"
            alias.symlink_to(source.parent, target_is_directory=True)
            refused(error="authorization_archive_invalid_target", selected_key=b"",
                    selected_source=alias / source.name)
            alias.unlink()
            destination.parent.chmod(0o755)
            try:
                refused(error="authorization_archive_invalid_target", selected_key=b"")
            finally:
                destination.parent.chmod(0o700)

            for parent in (source.parent, destination.parent):
                descriptor = os.open(parent, os.O_RDONLY)
                try:
                    fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    refused(error="authorization_archive_busy")
                finally:
                    os.close(descriptor)
            self.assertEqual(self.file_state(source), original)
            self.assertFalse(destination.exists())

            source.chmod(0o644)
            try:
                refused(error="authorization_archive_permissions")
            finally:
                source.chmod(0o600)
            linked = source.with_name("linked.enc")
            os.link(source, linked)
            try:
                refused(error="authorization_archive_invalid_target")
            finally:
                linked.unlink()
            destination.symlink_to(source)
            refused(error="authorization_archive_invalid_target")
            destination.unlink()
            destination.write_bytes(path.read_bytes())
            destination.chmod(0o600)
            wrong_destination = self.file_state(destination)
            refused(error="authorization_archive_exists")
            self.assertEqual(self.file_state(destination), wrong_destination)
            self.assertEqual(self.file_state(source), original)
            destination.write_bytes(original[0])
            destination.chmod(0o644)
            before_permissions = self.file_state(destination)
            refused(error="authorization_archive_permissions")
            self.assertEqual(self.file_state(destination), before_permissions)
            destination.chmod(0o600)

            # A sealed administrator policy is authenticated on this management
            # path too, before either retained archive can be released.
            sealed = durable.sealed.SealedAuthorizationFlowTests.seal_configuration(
                self, configuration, root_seed, key, 1,
            )
            self.write_configuration(directory / "credentials.json", sealed)
            self.write_checkpoint(directory, sealed)
            self.transfer(directory, sealed, path, state_hash, initial_hash,
                          source, destination, wrong_key, 1, 0, error="authorization_integrity")
            self.assertEqual(self.file_state(source), original)
            retained = self.file_state(destination)
            self.transfer(directory, sealed, path, state_hash, initial_hash,
                          source, destination, key, 1, 0)
            self.assertEqual(self.file_state(destination), retained, "pre-existing exact destination must not be rewritten")
            self.transfer(directory, sealed, path, state_hash, initial_hash,
                          source, destination, key, 1, 0)
            self.assertEqual(self.file_state(destination), retained)

            restarted = self.start_server(directory, sealed, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(restarted)
                _, fresh = self.open_subject(owners, restarted, context, sealed.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after corrected archive transfer", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(destination), retained)

    def test_lost_output_requires_a_verified_retained_copy_and_third_source_content_is_never_removed(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-archive-transfer-output-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            source = self.archive_directory(directory) / "history.enc"
            destination = self.destination_directory(directory) / "history.enc"
            self.archive_current(directory, configuration, path, initial_hash, source, key, 0)
            archived = source.read_bytes()
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                state_hash = server.state_hash
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            current = self.file_state(path)
            arguments = self.transfer_arguments(
                directory, configuration, path, state_hash, initial_hash, source, destination,
            )
            self.broken_output(arguments, key, "authorization_archive_unknown")
            self.assertFalse(source.exists())
            self.assertEqual(destination.read_bytes(), archived)
            self.assertEqual(self.file_state(path), current)
            retained = self.file_state(destination)
            self.transfer(directory, configuration, path, state_hash, initial_hash,
                          source, destination, key, 1, 0)
            self.assertEqual(self.file_state(destination), retained)

            # Absence alone is never success: the destination remains subject to
            # its independent expected hash and complete authenticated decoding.
            destination.write_bytes(path.read_bytes())
            invalid = self.file_state(destination)
            self.transfer(directory, configuration, path, state_hash, initial_hash,
                          source, destination, key, 1, 0, error="authorization_state_mismatch")
            self.assertEqual(self.file_state(destination), invalid)
            destination.unlink()
            self.transfer(directory, configuration, path, state_hash, initial_hash,
                          source, destination, key, 1, 0, error="authorization_archive_unavailable")
            self.assertFalse(source.exists())
            self.assertFalse(destination.exists())
            # The trusted fixture explicitly restores retained encrypted bytes;
            # the product never reconstructs a missing archive or grants access.
            destination.write_bytes(archived)
            destination.chmod(0o600)
            source.write_bytes(path.read_bytes())
            source.chmod(0o600)
            third = self.file_state(source)
            valid_destination = self.file_state(destination)
            self.transfer(directory, configuration, path, state_hash, initial_hash,
                          source, destination, key, 1, 0, error="authorization_state_mismatch")
            self.assertEqual(self.file_state(source), third)
            self.assertEqual(self.file_state(destination), valid_destination)
            source.unlink()
            self.transfer(directory, configuration, path, state_hash, initial_hash,
                          source, destination, key, 1, 0)
            self.assertEqual(self.file_state(destination), valid_destination)

            restarted = self.start_server(directory, configuration, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(restarted)
                _, fresh = self.open_subject(owners, restarted, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after unknown archive transfer", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(destination), valid_destination)
            self.assertEqual(list(source.parent.iterdir()), [])
