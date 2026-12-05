"""Real encrypted consent decisions, live capability loss and explicit recovery."""
from contextlib import ExitStack
import hashlib
import os
from pathlib import Path
import tempfile
import unittest

from scripts.tests import test_authorization_state as durable


subjects = durable.subjects


@unittest.skipUnless(os.name == "posix", "durable consent requires POSIX private files and pipes")
class UserDecisionFlowTests(durable._AuthorizationStateFixture):
    @staticmethod
    def approve_extension(server):
        for capability in ("subscribe", "read", "invoke"):
            server.approve("approve extension " + capability, allow=True)

    def assert_unapproved_startup(self, server):
        self.assertFalse(server.status()["authorization_locked"])
        self.assertEqual(server.metrics()["application_execution"]["count"], 0)
        self.assertEqual(server.metrics()["accepted"], 0)
        self.assertEqual(server._request("start app"), "control_rejected permission_denied")

    def test_live_extension_revoke_preserves_both_sessions_and_saved_allow_never_restores_grants(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-user-decisions-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                # Whole-lock refusal occurs before any consent prompt or receipt.
                before = self.file_state(path)
                self.assertEqual(server._request("approve app"), "control_rejected authorization_locked")
                self.assertEqual(self.file_state(path), before)
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                left_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before capability revoke", 0)
                execution_before_refresh = server.metrics()["application_execution"]
                left_before_refresh, right_before_refresh = left.snapshot, right.snapshot
                server.approve("approve app", allow=True)
                # AppHandle approval deliberately republishes the current authorized
                # view. A refreshed grant must preserve each subject's exact
                # snapshot, including its independently owned request floor.
                self.assertEqual(left.receive_snapshot(), left_before_refresh)
                self.assertEqual(right.receive_snapshot(), right_before_refresh)
                self.assertEqual(server.metrics()["application_execution"], execution_before_refresh)
                self.assertEqual(server._request("start app"), "control_rejected application_already_running")
                self.approve_extension(server)
                server.control("start extension")
                application_before = server.status()["application"]
                before = self.file_state(path)

                decision = self.prepare(server, "revoke read", server.state_hash)
                # Before any external ACK, Host already refuses the revoked
                # extension while the application and both real sessions work.
                self.assertEqual(self.file_state(path), before)
                self.send_and_observe(right, left, "subject:bob", "synthetic during revoke handoff", 0)
                self.commit(server, decision, path)
                self.assertEqual(server.status()["application"], application_before)
                self.assertEqual(server._request("start extension"), "control_rejected permission_denied")
                self.send_and_observe(left, right, "subject:alice", "synthetic after capability revoke", 1)

                # A fresh yes changes the saved decision, but start remains an
                # explicit action and each unaffected capability keeps its grant.
                server.approve("approve extension read", allow=True)
                self.assertEqual(server.status()["application"], application_before)
                server.control("start extension")
                server.control("stop extension")
                self.send_and_observe(right, left, "subject:bob", "synthetic after explicit reapproval", 1)
                current_hash = server.state_hash
                self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), current_hash)
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            restarted = self.start_server(directory, configuration, key, path, current_hash)
            restarted_process = restarted.process
            try:
                self.assert_unapproved_startup(restarted)
                self.assert_cookie_rejected(restarted.origin, context, left_cookie)
                self.approve_and_start(restarted)
                # Neither saved app Allow nor any of the three saved extension
                # Allows is a reusable grant in a new process.
                self.assertEqual(restarted._request("start extension"), "control_rejected permission_denied")
                restarted.approve("approve extension read", allow=True)
                self.assertEqual(restarted._request("start extension"), "control_rejected permission_denied")
                for capability in ("subscribe", "invoke"):
                    restarted.approve("approve extension " + capability, allow=True)
                restarted.control("start extension")
                restarted.control("stop extension")
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[0])
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after fresh process consent", 0)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

    def test_denied_extension_preserves_application_then_denied_app_refuses_stale_input_until_new_consent(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-denied-decisions-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                _, websocket = self.open_subject(owners, server, context, configuration.tokens[0])
                self.send_and_observe(websocket, None, "subject:alice", "synthetic before explicit denial", 0)
                self.approve_extension(server)
                server.control("start extension")
                application_before = server.status()["application"]
                before = self.file_state(path)
                denied_extension = server.prepare_approval("approve extension read", allow=False)
                self.assertEqual(self.file_state(path), before)
                self.send_and_observe(websocket, None, "subject:alice", "synthetic during denied read", 1)
                self.commit(server, denied_extension, path,
                            response="control_rejected extension_consent_denied")
                self.assertEqual(server.status()["application"], application_before)
                self.assertEqual(server._request("start extension"), "control_rejected permission_denied")

                denied_app = server.prepare_approval("approve app", allow=False)
                self.assertEqual(websocket.read_json(), {
                    "version": 1, "kind": "unavailable", "code": "plugin_disabled",
                })
                websocket.send({"version": 1, "kind": "input", "id": 3,
                                "revision": websocket.snapshot["revision"],
                                "inputRevision": websocket.snapshot["inputRevision"],
                                "action": "send", "value": "synthetic stale denied input"})
                refusal = websocket.read_json()
                self.assertEqual((refusal["kind"], refusal["id"], refusal["status"], refusal["code"]),
                                 ("result", 3, "rejected", "plugin_disabled"))
                self.commit(server, denied_app, path, response="control_rejected application_consent_denied")
                self.assertEqual(server.metrics()["accepted"], 2)
                self.assertEqual(server._request("start app"), "control_rejected permission_denied")
                state_hash = server.state_hash
                websocket.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            restarted = self.start_server(directory, configuration, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assert_unapproved_startup(restarted)
                self.approve_and_start(restarted)
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[0])
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic denial superseded by fresh yes", 0)
                revoked_app = self.prepare(restarted, "revoke app", restarted.state_hash)
                self.assertEqual(fresh.read_json(), {
                    "version": 1, "kind": "unavailable", "code": "plugin_disabled",
                })
                self.commit(restarted, revoked_app, path)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                restarted.approve("approve app", allow=True)
                # New consent republishes availability while the application
                # remains disabled; only its separate start restores a view.
                self.assertEqual(fresh.read_json(), {
                    "version": 1, "kind": "unavailable", "code": "plugin_disabled",
                })
                restarted.control("start app")
                self.assertIsNone(restarted.status()["application"]["call_error"])
                reset = fresh.receive_snapshot()
                self.assertEqual(reset["view"]["items"], [])
                self.assertEqual(reset["requestFloor"], 1)
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after live app revoke recovery", 1)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

    def test_lost_allow_ack_requires_forward_recovery_and_fresh_consent_even_after_restoring_saved_allow(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-consent-handoff-") as temporary, tempfile.TemporaryFile() as diagnostic:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash, diagnostic=diagnostic)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                before = self.file_state(path)
                decision = server.prepare_approval("approve app", allow=True)
                server.retain(decision)
                self.assertEqual(self.file_state(path), before)
                server.process.stdin.close()
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 1)
            finally:
                server.close()
            self.assertFalse(server.reader.is_alive())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"authorization_state_unconfirmed\n")
            self.assertEqual(self.file_state(path), before)
            self.command(self.startup_arguments(directory, configuration, path, decision.proposed_hash), key,
                         error="authorization_state_mismatch")
            self.recover(directory, configuration, path, key, decision)
            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_unapproved_startup(restarted)
                self.approve_and_start(restarted)
                self.assertNotEqual(restarted.state_hash, decision.proposed_hash)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

    def test_revoke_commit_file_failure_stops_without_regrant_and_external_candidate_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-consent-precommit-") as temporary, \
                tempfile.TemporaryFile() as diagnostic, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash, diagnostic=diagnostic)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                self.approve_extension(server)
                server.control("start extension")
                context = self.tls_context(directory)
                _, websocket = self.open_subject(owners, server, context, configuration.tokens[0])
                before = self.file_state(path)
                decision = self.prepare(server, "revoke invoke", server.state_hash)
                server.retain(decision)
                self.send_and_observe(websocket, None, "subject:alice", "synthetic while invoke is revoked", 0)
                # Only synthetic file mode changes; no real key or identity is
                # written. The real private-file precommit check must reject it.
                path.chmod(0o644)
                server.process.stdin.write(("commit authorization " + decision.proposed_hash + "\n").encode("ascii"))
                server.process.stdin.flush()
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 1)
                websocket.close()
            finally:
                server.close()
            self.assertFalse(server.reader.is_alive())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"authorization_state_permissions\n")
            self.assertEqual(path.read_bytes(), before[0])
            path.chmod(0o600)
            self.assertEqual(self.file_state(path), before)
            self.command(self.startup_arguments(directory, configuration, path, decision.proposed_hash), key,
                         error="authorization_state_mismatch")
            self.recover(directory, configuration, path, key, decision)
            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_unapproved_startup(restarted)
                self.approve_and_start(restarted)
                self.assertEqual(restarted._request("start extension"), "control_rejected permission_denied")
                self.approve_extension(restarted)
                restarted.control("start extension")
                restarted.control("stop extension")
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
