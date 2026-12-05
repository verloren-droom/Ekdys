"""Stopped authorization history retention through real CLI, files and TLS/WSS."""
from contextlib import ExitStack
import fcntl
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from scripts.tests import test_authorization_state as durable


subjects = durable.subjects
ROOT, SERVER = durable.ROOT, durable.SERVER


@unittest.skipUnless(os.name == "posix", "authorization archives require private POSIX files and pipes")
class AuthorizationArchiveFlowTests(durable._AuthorizationStateFixture):
    def archive_arguments(self, directory, configuration, path, state_hash, archive):
        return self.state_command(directory, configuration, "--archive-authorization-state",
                                  path, state_hash, str(archive))

    def archive(self, directory, configuration, path, state_hash, archive, key, count, *, error=None):
        before = tuple(self.file_state(item) for item in (
            path, directory / "credentials.json", directory / "checkpoint/current.json",
        ))
        result = self.command(self.archive_arguments(directory, configuration, path, state_hash, archive),
                              key, error=error)
        expected = f"authorization_state_archived {count + 1} {count} {state_hash}\n".encode("ascii")
        self.assertEqual(result, expected if error is None else b"")
        self.assertEqual(tuple(self.file_state(item) for item in (
            path, directory / "credentials.json", directory / "checkpoint/current.json",
        )), before)
        if error is None:
            self.assertEqual(archive.read_bytes(), path.read_bytes())
            self.assertEqual(len(archive.read_bytes()), 2144)
            self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), state_hash)
            self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
            self.assertEqual(archive.stat().st_nlink, 1)
        return result

    def test_stop_archive_repeat_and_restart_require_fresh_grants_without_changing_current_history(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-history-archive-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            archive = self.archive_directory(directory) / "first.enc"
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                left_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before stopped archive", 0)
                before_status, before_metrics = server.status(), server.metrics()
                self.archive(directory, configuration, path, server.state_hash, archive, key, 2,
                             error="authorization_state_busy")
                self.assertFalse(archive.exists())
                self.assertEqual(server.status(), before_status)
                self.assertEqual(server.metrics(), before_metrics)
                self.send_and_observe(right, left, "subject:bob", "synthetic after live archive refusal", 0)
                state_hash = server.state_hash
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            current = self.file_state(path)
            self.archive(directory, configuration, path, state_hash, archive, key, 2)
            retained = self.file_state(archive)
            self.archive(directory, configuration, path, state_hash, archive, key, 2)
            self.assertEqual(self.file_state(archive), retained, "repeat confirmation must not rewrite the archive")
            self.assertEqual(self.file_state(path), current)
            self.assertEqual(sorted(item.name for item in archive.parent.iterdir()), [archive.name])

            restarted = self.start_server(directory, configuration, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assertEqual(self.file_state(path), current)
                self.assertEqual(restarted._request("audit authorization"),
                                 f"authorization_audit 3 2 256 {state_hash} 1 {'0' * 64}")
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_cookie_rejected(restarted.origin, context, left_cookie)
                self.approve_and_start(restarted)
                state_hash = restarted.state_hash
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[0])
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic fresh grant after archive", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

            self.archive(directory, configuration, path, state_hash, archive, key, 3,
                         error="authorization_archive_exists")
            self.assertEqual(self.file_state(archive), retained)
            latest = archive.parent / "next.enc"
            self.archive(directory, configuration, path, state_hash, latest, key, 3)
            self.assertEqual(self.file_state(archive), retained)
            self.assertEqual(sorted(item.name for item in archive.parent.iterdir()), ["first.enc", "next.enc"])

    def test_material_target_and_pipe_failures_preserve_current_then_authenticated_archive_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-history-archive-failures-") as temporary:
            directory = Path(temporary)
            configuration, key, root_seed, _, path, state_hash = self.fixture(directory)
            archive_directory = self.archive_directory(directory)
            archive = archive_directory / "history.enc"
            arguments = self.archive_arguments(directory, configuration, path, state_hash, archive)
            current = self.file_state(path)

            for request in (key[:31], key + b"\x00"):
                with self.subTest(key_bytes=len(request)):
                    self.archive(directory, configuration, path, state_hash, archive, request, 0,
                                 error="invalid_authorization_key")
                    self.assertFalse(archive.exists())
            wrong_key = bytes([key[0] ^ 1]) + key[1:]
            self.archive(directory, configuration, path, state_hash, archive, wrong_key, 0,
                         error="authorization_state_integrity")
            self.archive(directory, configuration, path, "0" * 64, archive, key, 0,
                         error="authorization_state_mismatch")
            self.assertFalse(archive.exists())

            # Rejected regular stdin remains empty: no synthetic key is written
            # to disk merely to exercise the pipe-only contract.
            with tempfile.TemporaryFile() as empty_input, tempfile.TemporaryFile() as output, \
                    tempfile.TemporaryFile() as diagnostic:
                _, code, outlived = subjects.run_process_group(
                    [str(SERVER), *arguments], lambda child: child.wait(timeout=5), cwd=ROOT,
                    stdin=empty_input, stdout=output, stderr=diagnostic,
                )
                output.seek(0)
                diagnostic.seek(0)
                self.assertEqual((code, outlived, output.read(257), diagnostic.read(1025)),
                                 (1, False, b"", b"authorization_key_requires_pipe\n"))
            self.assertEqual(self.file_state(path), current)

            # All three actual directory identities must be independent. Empty
            # key input verifies that public location errors precede key reads.
            for parent in (path.parent, directory, directory / "checkpoint"):
                with self.subTest(shared_directory=parent.name):
                    self.archive(directory, configuration, path, state_hash, parent / "archive.enc", b"", 0,
                                 error="authorization_archive_invalid_target")
            directory_alias = directory / "archive-link"
            directory_alias.symlink_to(archive_directory, target_is_directory=True)
            self.archive(directory, configuration, path, state_hash, directory_alias / "history.enc", b"", 0,
                         error="authorization_archive_invalid_target")
            directory_alias.unlink()
            archive_directory.chmod(0o755)
            try:
                self.archive(directory, configuration, path, state_hash, archive, b"", 0,
                             error="authorization_archive_invalid_target")
            finally:
                archive_directory.chmod(0o700)

            descriptor = os.open(archive_directory, os.O_RDONLY)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.archive(directory, configuration, path, state_hash, archive, key, 0,
                             error="authorization_archive_busy")
            finally:
                os.close(descriptor)
            self.assertFalse(archive.exists())

            archive.symlink_to(path)
            self.archive(directory, configuration, path, state_hash, archive, key, 0,
                         error="authorization_archive_invalid_target")
            archive.unlink()
            archive.mkdir(mode=0o700)
            self.archive(directory, configuration, path, state_hash, archive, key, 0,
                         error="authorization_archive_invalid_target")
            archive.rmdir()
            archive.write_bytes(path.read_bytes())
            archive.chmod(0o644)
            before_permissions = self.file_state(archive)
            self.archive(directory, configuration, path, state_hash, archive, key, 0,
                         error="authorization_archive_permissions")
            self.assertEqual(self.file_state(archive), before_permissions)
            archive.chmod(0o600)
            for damaged in (b"\xff", b"x" * 4097):
                with self.subTest(damaged_bytes=len(damaged)):
                    archive.write_bytes(damaged)
                    bad = self.file_state(archive)
                    self.archive(directory, configuration, path, state_hash, archive, key, 0,
                                 error="invalid_authorization_archive")
                    self.assertEqual(self.file_state(archive), bad)
            archive.unlink()

            original = path.read_bytes()
            damaged = original[:-1] + (b"0" if original[-1:] != b"0" else b"1")
            path.write_bytes(damaged)
            self.archive(directory, configuration, path, state_hash, archive, key, 0,
                         error="authorization_state_mismatch")
            self.archive(directory, configuration, path, hashlib.sha256(damaged).hexdigest(), archive, key, 0,
                         error="authorization_state_integrity")
            self.assertFalse(archive.exists())
            # This trusted fixture restores the exact newest ciphertext it
            # retained; it is not a product fallback or automatic repair.
            path.write_bytes(original)
            restored = self.file_state(path)

            sealed = durable.sealed.SealedAuthorizationFlowTests.seal_configuration(
                self, configuration, root_seed, key, 1,
            )
            self.write_configuration(directory / "credentials.json", sealed)
            self.write_checkpoint(directory, sealed)
            self.archive(directory, sealed, path, state_hash, archive, wrong_key, 0,
                         error="authorization_integrity")
            self.assertFalse(archive.exists())
            self.archive(directory, sealed, path, state_hash, archive, key, 0)
            self.assertEqual(self.file_state(path), restored)
            retained = self.file_state(archive)
            self.archive(directory, sealed, path, state_hash, archive, key, 0)
            self.assertEqual(self.file_state(archive), retained)
            self.assertEqual(sorted(item.name for item in archive_directory.iterdir()), [archive.name])

    def test_lost_success_output_keeps_exact_ciphertext_and_reconfirmation_does_not_rewrite(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-history-archive-output-") as temporary:
            directory = Path(temporary)
            configuration, key, _, _, path, state_hash = self.fixture(directory)
            archive = self.archive_directory(directory) / "history.enc"
            arguments = self.archive_arguments(directory, configuration, path, state_hash, archive)
            before = tuple(self.file_state(item) for item in (
                path, directory / "credentials.json", directory / "checkpoint/current.json",
            ))
            read_descriptor, write_descriptor = os.pipe()
            try:
                os.close(read_descriptor)
                with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output, \
                        tempfile.TemporaryFile() as diagnostic:
                    write_descriptor = None
                    _, code, outlived = subjects.run_process_group(
                        [str(SERVER), *arguments], lambda child: child.communicate(input=key, timeout=5),
                        cwd=ROOT, stdin=subprocess.PIPE, stdout=broken_output, stderr=diagnostic,
                    )
                    diagnostic.seek(0)
                    self.assertEqual((code, outlived, diagnostic.read(1025)),
                                     (1, False, b"authorization_archive_unknown\n"))
            finally:
                if write_descriptor is not None:
                    os.close(write_descriptor)
            self.assertEqual(tuple(self.file_state(item) for item in (
                path, directory / "credentials.json", directory / "checkpoint/current.json",
            )), before)
            self.assertEqual(archive.read_bytes(), path.read_bytes())
            retained = self.file_state(archive)
            self.archive(directory, configuration, path, state_hash, archive, key, 0)
            self.assertEqual(self.file_state(archive), retained)
            self.archive(directory, configuration, path, state_hash, archive, key, 0)
            self.assertEqual(self.file_state(archive), retained)
            self.assertEqual(sorted(item.name for item in archive.parent.iterdir()), [archive.name])
