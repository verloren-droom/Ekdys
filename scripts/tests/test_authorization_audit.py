"""Authenticated decision history through real private files, control, TLS and WSS."""
from contextlib import ExitStack
import hashlib
import os
from pathlib import Path
import secrets
import tempfile
import unittest

from scripts.tests import test_authorization_state as durable


subjects = durable.subjects
server_fixture = durable.server_fixture


@unittest.skipUnless(os.name == "posix", "authorization history requires POSIX private files and pipes")
class AuthorizationAuditFlowTests(durable._AuthorizationStateFixture):
    def assert_audit(self, server, path, count):
        """Query twice and require exact metadata with no authority side effect."""
        before = self.file_state(path)
        status, metrics, executions = server.status(), server.metrics(), server.executions()
        expected = f"authorization_audit {count + 1} {count} 256 {server.state_hash} 1 {'0' * 64}"
        for _ in range(2):
            self.assertEqual(server._request("audit authorization"), expected)
        self.assertEqual(self.file_state(path), before)
        self.assertEqual(server.status(), status)
        self.assertEqual(server.metrics(), metrics)
        self.assertEqual(server.executions(), executions)

    def assert_failed_supervision(self, server, process, diagnostic, error):
        self.assertEqual(process.returncode, 1)
        self.assertFalse(server.reader.is_alive())
        with server.reader_lock:
            self.assertEqual(server.reader_error, "server_control_closed")
        # The joined sole producer leaves one EOF marker when every real reply
        # has been consumed. line() intentionally raises for that terminal
        # marker, so inspect the completed queue without changing its contract.
        self.assertEqual(server.lines.qsize(), 1)
        self.assertIsNone(server.lines.get_nowait(), "failed control must not publish a successful result")
        self.assertTrue(server.lines.empty())
        with self.assertRaises(ProcessLookupError):
            os.killpg(process.pid, 0)
        diagnostic.seek(0)
        self.assertEqual(diagnostic.read(1025), (error + "\n").encode("ascii"))

    def test_decisions_and_history_continue_after_restart_without_query_grants_or_session_changes(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-audit-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash)
            process = server.process
            try:
                self.assert_audit(server, path, 0)
                self.assertEqual(server._request("approve app"), "control_rejected authorization_locked")
                self.assert_audit(server, path, 0)
                self.unlock(server, initial_hash, path)
                self.assert_audit(server, path, 1)
                self.approve_and_start(server)
                left_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before history query", 0)
                self.assert_audit(server, path, 2)
                for capability in ("subscribe", "read", "invoke"):
                    server.approve("approve extension " + capability, allow=True)
                server.control("start extension")
                self.assert_audit(server, path, 5)
                application = server.status()["application"]
                revoke = self.prepare(server, "revoke read", server.state_hash)
                self.commit(server, revoke, path)
                self.assert_audit(server, path, 6)
                self.assertEqual(server.status()["application"], application)
                self.assertEqual(server._request("start extension"), "control_rejected permission_denied")
                # Both existing sessions and their separate request floors work
                # after the read-only query and the extension-only revocation.
                self.send_and_observe(right, left, "subject:bob", "synthetic after history query", 0)
                self.send_and_observe(left, right, "subject:alice", "synthetic same session remains valid", 1)
                self.assert_audit(server, path, 6)
                state_hash = server.state_hash
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            restarted = self.start_server(directory, configuration, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, path, 6)
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_cookie_rejected(restarted.origin, context, left_cookie)
                self.approve_and_start(restarted)
                self.assertEqual(restarted._request("start extension"), "control_rejected permission_denied")
                for capability in ("subscribe", "read", "invoke"):
                    restarted.approve("approve extension " + capability, allow=True)
                restarted.control("start extension")
                restarted.control("stop extension")
                self.assert_audit(restarted, path, 10)
                _, fresh = self.open_subject(owners, restarted, context, configuration.tokens[0])
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after history restart", 0)
                self.assert_audit(restarted, path, 10)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

        # The same trusted control command has an explicit refusal in volatile
        # mode; it must leave the current real business connection usable.
        with tempfile.TemporaryDirectory(prefix="ekdys-volatile-audit-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            self.lan_address = server_fixture.default_lan_address()
            server_fixture.certificates(directory, self.lan_address)
            entries = [("subject:alice", secrets.token_hex(32)), ("subject:bob", secrets.token_hex(32))]
            configuration = self.create_configuration(entries, secrets.token_bytes(32))
            server = subjects.SubjectFlowTests.start_server(self, directory, configuration)
            process = server.process
            try:
                _, websocket = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(websocket, None, "subject:alice", "synthetic before volatile audit refusal", 0)
                before = self.file_state(directory / "credentials.json")
                self.assertEqual(server._request("audit authorization"),
                                 "control_rejected authorization_state_required")
                self.assertEqual(self.file_state(directory / "credentials.json"), before)
                self.send_and_observe(websocket, None, "subject:alice", "synthetic after volatile audit refusal", 1)
                websocket.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

    def test_unacknowledged_candidate_is_absent_until_forward_recovery_appends_once(self):
        for acknowledgement in ("wrong", "eof"):
            with self.subTest(acknowledgement=acknowledgement), \
                    tempfile.TemporaryDirectory(prefix="ekdys-audit-handoff-") as temporary, \
                    tempfile.TemporaryFile() as diagnostic, ExitStack() as owners:
                directory = Path(temporary)
                configuration, key, _, _, path, initial_hash = self.fixture(directory)
                server = self.start_server(directory, configuration, key, path, initial_hash, diagnostic=diagnostic)
                process = server.process
                try:
                    self.unlock(server, initial_hash, path)
                    self.approve_and_start(server)
                    _, websocket = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                    self.send_and_observe(websocket, None, "subject:alice", "synthetic before unconfirmed history", 0)
                    self.assert_audit(server, path, 2)
                    before = self.file_state(path)
                    decision = server.prepare_approval("approve extension read", allow=True)
                    self.assertEqual(decision.revision, 4)
                    server.retain(decision)
                    self.assertEqual(self.file_state(path), before)
                    if acknowledgement == "wrong":
                        server.process.stdin.write(("commit authorization " + "0" * 64 + "\n").encode("ascii"))
                        server.process.stdin.flush()
                    else:
                        server.process.stdin.close()
                    process.wait(timeout=5)
                    websocket.close()
                finally:
                    server.close()
                self.assert_failed_supervision(server, process, diagnostic, "authorization_state_unconfirmed")
                self.assertEqual(self.file_state(path), before)
                self.command(self.startup_arguments(directory, configuration, path, decision.proposed_hash), key,
                             error="authorization_state_mismatch")
                self.recover(directory, configuration, path, key, decision)
                installed = self.file_state(path)
                self.recover(directory, configuration, path, key, decision)
                self.assertEqual(self.file_state(path), installed)

                restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
                restarted_process = restarted.process
                try:
                    self.assert_audit(restarted, path, 3)
                    self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                    self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                    self.approve_and_start(restarted)
                    self.assert_audit(restarted, path, 4)
                    _, fresh = self.open_subject(owners, restarted, self.tls_context(directory), configuration.tokens[0])
                    self.send_and_observe(fresh, None, "subject:alice", "synthetic after recovered history", 0)
                    self.assert_audit(restarted, path, 4)
                    fresh.close()
                    restarted.shutdown()
                finally:
                    restarted.close()
                self.assert_stopped(restarted, restarted_process)

    def test_full_history_stops_on_emergency_revoke_without_emitting_candidate_or_restoring_grants(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-audit-capacity-") as temporary, \
                tempfile.TemporaryFile() as diagnostic, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash, diagnostic=diagnostic)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                _, websocket = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(websocket, None, "subject:alice", "synthetic before history fills", 0)
                self.assert_audit(server, path, 2)
                # Each explicit yes checks the exact original manifest prompt
                # and retains its independently hashed candidate before ACK.
                # Repeated same-value decisions must consume distinct entries;
                # the extension remains unstarted throughout this finite loop.
                for count in range(3, 257):
                    server.approve("approve extension read", allow=True)
                    self.assertEqual(server.retained_decisions[-1].revision, count + 1)
                self.assertEqual(len(server.retained_decisions), 256)
                self.assert_audit(server, path, 256)
                self.assertEqual(len(path.read_bytes()), 2144)
                self.send_and_observe(websocket, None, "subject:alice", "synthetic at full history", 1)
                before, state_hash = self.file_state(path), server.state_hash

                # The trusted route invalidates the Host permission before
                # discovering that this decision cannot fit. Supervision then
                # stops; it must neither publish a candidate nor retain access.
                # Shutdown may close WSS before its unavailable frame reaches
                # the client, so this test proves termination rather than a
                # particular ordering between that frame and socket closure.
                server.process.stdin.write(b"revoke app\n")
                server.process.stdin.flush()
                process.wait(timeout=5)
                websocket.close()
            finally:
                server.close()
            self.assert_failed_supervision(server, process, diagnostic, "authorization_history_capacity")
            self.assertEqual(self.file_state(path), before)
            self.assertEqual(server.state_hash, state_hash)
            self.assertEqual(len(server.retained_decisions), 256)

            restarted = self.start_server(directory, configuration, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, path, 256)
                self.assertEqual(self.file_state(path), before)
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_audit(restarted, path, 256)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(path), before)

    def test_tampered_current_file_stops_audit_and_refuses_both_recovery_and_snapshot_fallback(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-audit-corruption-") as temporary, \
                tempfile.TemporaryFile() as diagnostic, ExitStack() as owners:
            directory = Path(temporary)
            configuration, key, _, _, path, initial_hash = self.fixture(directory)
            server = self.start_server(directory, configuration, key, path, initial_hash, diagnostic=diagnostic)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                _, websocket = self.open_subject(owners, server, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(websocket, None, "subject:alice", "synthetic before history corruption", 0)
                self.assert_audit(server, path, 2)
                current = server.retained_decisions[-1]
                ciphertext = current.ciphertext.encode("ascii")
                tampered = ciphertext[:-1] + (b"0" if ciphertext[-1:] != b"0" else b"1")
                path.write_bytes(tampered)
                # Bypass the cooperative lease as an untrusted local writer.
                # The query must re-read through its held FD, never trust only
                # the previously authenticated in-memory history.
                server.process.stdin.write(b"audit authorization\n")
                server.process.stdin.flush()
                process.wait(timeout=5)
                websocket.close()
            finally:
                server.close()
            self.assert_failed_supervision(server, process, diagnostic, "authorization_state_mismatch")
            self.assertEqual(path.read_bytes(), tampered)
            self.command(self.startup_arguments(directory, configuration, path, current.proposed_hash), key,
                         error="authorization_state_mismatch")
            matching_tampered_hash = hashlib.sha256(tampered).hexdigest()
            self.command(self.startup_arguments(directory, configuration, path, matching_tampered_hash), key,
                         error="authorization_state_integrity")
            self.recover(directory, configuration, path, key, current, error="authorization_state_mismatch")
            self.assertEqual(path.read_bytes(), tampered)

            invalid = b"g" + tampered[1:]
            path.write_bytes(invalid)
            self.command(self.startup_arguments(directory, configuration, path, hashlib.sha256(invalid).hexdigest()), key,
                         error="invalid_authorization_state")
            self.recover(directory, configuration, path, key, current, error="authorization_state_mismatch")
            self.assertEqual(path.read_bytes(), invalid)

            # A test-only trusted operator restores the exact LATEST externally
            # retained ciphertext, not an older snapshot. This direct fixture
            # action is not a product recovery fallback for third states.
            path.write_bytes(ciphertext)
            restored = self.file_state(path)
            self.command(self.startup_arguments(directory, configuration, path, current.previous_hash), key,
                         error="authorization_state_mismatch")
            self.assertEqual(self.file_state(path), restored)
            self.recover(directory, configuration, path, key, current)
            self.assertEqual(self.file_state(path), restored)
            restarted = self.start_server(directory, configuration, key, path, current.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_audit(restarted, path, 2)
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(restarted)
                self.assert_audit(restarted, path, 3)
                _, fresh = self.open_subject(owners, restarted, self.tls_context(directory), configuration.tokens[0])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after trusted history restoration", 0)
                self.assert_audit(restarted, path, 3)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
