"""Explicit encrypted history rotation through real control, files and TLS/WSS."""
from contextlib import ExitStack
from dataclasses import replace
import fcntl
import os
from pathlib import Path
import tempfile
import unittest

from scripts.tests import test_authorization_state as durable


@unittest.skipUnless(os.name == "posix", "authorization rotation requires private POSIX files and pipes")
class AuthorizationRotationFlowTests(durable._AuthorizationStateFixture):
    def test_full_history_rotates_after_stop_then_new_consent_restores_business_without_old_grants(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-rotation-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            archive = self.archive_directory(directory) / "segment.enc"
            self.prepare_rotation(directory, configuration, path, initial_hash, archive, key,
                                  error="authorization_rotation_not_ready")
            self.assertFalse(archive.exists())
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before history rotation", 0)
                self.fill_history(server, path)
                before_status, before_metrics = server.status(), server.metrics()
                self.prepare_rotation(directory, configuration, path, server.state_hash, archive, key,
                                      error="authorization_state_busy")
                self.assertFalse(archive.exists())
                self.assertEqual(server.status(), before_status)
                self.assertEqual(server.metrics(), before_metrics)
                self.send_and_observe(right, left, "subject:bob", "synthetic after live rotation refusal", 0)
                full_hash = server.state_hash
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            full = self.file_state(path)
            decision = self.prepare_rotation(directory, configuration, path, full_hash, archive, key)
            self.assertEqual(decision.revision, 257, "rotation must retain the cumulative revision")
            retained = self.file_state(archive)
            self.command(self.startup_arguments(directory, configuration, path, decision.proposed_hash), key,
                         error="authorization_state_mismatch")
            self.assertEqual(self.file_state(path), full)
            self.commit_rotation(directory, configuration, path, archive, key, decision)
            installed = self.file_state(path)
            self.commit_rotation(directory, configuration, path, archive, key, decision)
            self.assertEqual(self.file_state(path), installed, "already-new confirmation must not rewrite current")
            self.assertEqual(self.file_state(archive), retained)
            self.command(self.startup_arguments(directory, configuration, path, full_hash), key,
                         error="authorization_state_mismatch")
            self.command(self.state_command(directory, configuration, "--initialize-authorization-state", path), key,
                         error="authorization_state_exists")
            self.assertEqual(self.file_state(path), installed)

            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, 0, 257, full_hash)
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_cookie_rejected(restarted.origin, context, cookie)
                self.prepare_rotation(directory, configuration, path, restarted.state_hash, archive, key,
                                      error="authorization_state_busy")
                self.approve_and_start(restarted)
                self.assertEqual(restarted.retained_decisions[-1].revision, 258)
                self.assert_audit(restarted, 1, 257, full_hash)
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[0])
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after explicit rotation and consent", 0)
                latest_hash = restarted.state_hash
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            latest = self.file_state(path)
            self.commit_rotation(directory, configuration, path, archive, key, decision,
                                 error="authorization_state_mismatch")
            self.assertEqual(self.file_state(path), latest)
            self.prepare_rotation(directory, configuration, path, latest_hash, archive.parent / "next.enc", key,
                                  error="authorization_rotation_not_ready")
            self.assertEqual(self.file_state(archive), retained)
            self.assertEqual(sorted(item.name for item in archive.parent.iterdir()), [archive.name])

    def test_both_commit_branches_require_exact_archive_and_reject_competing_or_ordinary_recovery(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-rotation-recovery-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            initial = path.read_bytes()
            archive = self.archive_directory(directory) / "segment.enc"
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                self.fill_history(server, path, locked=True)
                full_hash = server.state_hash
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            decision = self.prepare_rotation(directory, configuration, path, full_hash, archive, key)
            archived = archive.read_bytes()
            retained = self.file_state(archive)
            competing = self.prepare_rotation(directory, configuration, path, full_hash, archive, key)
            self.assertNotEqual(competing.proposed_hash, decision.proposed_hash)
            self.assertEqual(self.file_state(archive), retained)
            before = self.file_state(path)
            wrong_key = bytes([key[0] ^ 1]) + key[1:]
            self.commit_rotation(directory, configuration, path, archive, wrong_key, decision,
                                 error="authorization_state_integrity")
            altered = replace(decision, ciphertext=decision.ciphertext[:-1] +
                              ("0" if decision.ciphertext[-1] != "0" else "1"))
            self.commit_rotation(directory, configuration, path, archive, key, altered,
                                 error="authorization_state_mismatch")
            self.recover(directory, configuration, path, key, decision,
                         error="authorization_state_transition_invalid")
            descriptor = os.open(archive.parent, os.O_RDONLY)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.commit_rotation(directory, configuration, path, archive, key, decision,
                                     error="authorization_archive_busy")
            finally:
                os.close(descriptor)
            self.assertEqual(self.file_state(path), before)

            # Missing or replaced old material refuses both the old-current
            # installation and already-new confirmation. The trusted fixture
            # explicitly restores the exact retained bytes between attempts;
            # the application never repairs or adopts a different archive.
            for already_new in (False, True):
                with self.subTest(already_new=already_new):
                    before = self.file_state(path)
                    parked = archive.with_name("retained.enc")
                    archive.rename(parked)
                    try:
                        self.commit_rotation(directory, configuration, path, archive, key, decision,
                                             error="authorization_archive_unavailable")
                        self.assertFalse(archive.exists())
                        self.assertEqual(self.file_state(path), before)
                    finally:
                        parked.rename(archive)
                    archive.write_bytes(initial)
                    try:
                        bad = self.file_state(archive)
                        self.commit_rotation(directory, configuration, path, archive, key, decision,
                                             error="authorization_state_mismatch")
                        self.assertEqual(self.file_state(archive), bad)
                        self.assertEqual(self.file_state(path), before)
                    finally:
                        archive.write_bytes(archived)
                    self.commit_rotation(directory, configuration, path, archive, key, decision)
                    if already_new:
                        self.assertEqual(self.file_state(path), before)
            installed = self.file_state(path)
            self.commit_rotation(directory, configuration, path, archive, key, competing,
                                 error="authorization_state_mismatch")
            self.assertEqual(self.file_state(path), installed)
            self.command(self.state_command(directory, configuration, "--initialize-authorization-state", path), key,
                         error="authorization_state_exists")
            self.assertEqual(self.file_state(path), installed)

            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, 0, 257, full_hash)
                self.assert_locked(restarted)
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.unlock(restarted, decision.proposed_hash, path)
                self.approve_and_start(restarted)
                self.assert_audit(restarted, 2, 257, full_hash)
                _, fresh = self.open_subject(owners, restarted, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after locked rotation recovery", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(archive.read_bytes(), archived)
            self.assertEqual(sorted(item.name for item in archive.parent.iterdir()), [archive.name])

    def test_lost_prepare_or_commit_output_never_silently_adopts_current_and_explicit_confirmation_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-rotation-output-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            archive = self.archive_directory(directory) / "segment.enc"
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                self.fill_history(server, path)
                full_hash = server.state_hash
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)
            full = self.file_state(path)
            self.broken_output(self.state_command(
                directory, configuration, "--prepare-authorization-rotation", path, full_hash, str(archive),
            ), key, "control_io")
            self.assertEqual(self.file_state(path), full)
            self.assertEqual(archive.read_bytes(), full[0])
            retained = self.file_state(archive)
            decision = self.prepare_rotation(directory, configuration, path, full_hash, archive, key)
            self.assertEqual(self.file_state(archive), retained)
            self.broken_output(self.state_command(
                directory, configuration, "--commit-authorization-rotation", path,
                decision.previous_hash, decision.proposed_hash, str(archive),
            ), key + decision.ciphertext.encode("ascii"), "authorization_state_unknown")
            self.assertEqual(path.read_bytes(), decision.ciphertext.encode("ascii"))
            installed = self.file_state(path)
            self.command(self.startup_arguments(directory, configuration, path, full_hash), key,
                         error="authorization_state_mismatch")
            self.commit_rotation(directory, configuration, path, archive, key, decision)
            self.assertEqual(self.file_state(path), installed)
            self.assertEqual(self.file_state(archive), retained)

            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, 0, 257, full_hash)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(restarted)
                self.assert_audit(restarted, 1, 257, full_hash)
                _, fresh = self.open_subject(owners, restarted, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after unknown rotation confirmation", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(archive), retained)
