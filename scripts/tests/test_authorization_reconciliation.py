"""Separate signed-policy and encrypted-decision recovery through real owners."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import tempfile
import unittest

from scripts.ekdys_tools import server_client
from scripts.tests import test_authorization_state as durable


subjects = durable.subjects


@unittest.skipUnless(os.name == "posix", "authorization recovery requires POSIX private files and pipes")
class AuthorizationReconciliationFlowTests(durable._AuthorizationStateFixture):
    assert_credential_rejected = subjects.SubjectFlowTests.assert_credential_rejected
    assert_approval_rejected_by_policy = subjects.SubjectFlowTests.assert_approval_rejected_by_policy

    def protected_files(self, directory, path):
        return tuple(self.file_state(item) for item in (
            directory / "credentials.json", directory / "checkpoint/current.json", path,
        ))

    def check_configuration(self, directory, configuration, path, state_hash, key, *, error=None):
        before = self.protected_files(directory, path)
        output = self.command(self.startup_arguments(
            directory, configuration, path, state_hash, check=True,
        ), key, error=error)
        if error in ("credential_checkpoint_pending", "credential_checkpoint_mismatch"):
            self.assertEqual(output, b"")
        else:
            expected = b"authorization_key_required\n"
            if error is None:
                expected += b"config_ok\n"
            self.assertEqual(output, expected)
        self.assertEqual(self.protected_files(directory, path), before)

    def recover_configuration(self, directory, previous, candidate):
        return self.command([
            "--recover-credentials", str(directory / "credentials.json"),
            str(directory / "checkpoint/current.json"), previous.trusted_key,
            previous.administrator.configuration_hash, candidate.administrator.configuration_hash,
        ], candidate.envelope)

    def test_policy_and_decision_handoffs_recover_separately_before_fresh_authorized_business(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-reconciliation-") as temporary, \
                tempfile.TemporaryFile() as diagnostic, ExitStack() as owners:
            directory = Path(temporary)
            original, key, root_seed, state_id, path, initial_hash = self.fixture(directory)
            alice, bob = "subject:alice", "subject:bob"
            alice_token, bob_token = original.tokens
            authorization = durable.server_fixture.reference_authorization()
            authorization[1]["capabilities"].remove("host.event.read")
            restricted = self.create_configuration(
                [(alice, alice_token), (bob, bob_token)], root_seed,
                administrator=original.administrator, authorization=authorization,
                authorization_state=state_id,
            )
            revoked = self.create_configuration(
                [(bob, bob_token), (alice, None)], root_seed,
                administrator=original.administrator, authorization=authorization,
                authorization_state=state_id,
            )
            context = self.tls_context(directory)
            server = self.start_server(directory, original, key, path, initial_hash, diagnostic=diagnostic)
            process = server.process
            try:
                self.unlock(server, initial_hash, path)
                self.approve_and_start(server)
                for capability in ("subscribe", "read", "invoke"):
                    server.approve("approve extension " + capability, allow=True)
                server.control("start extension")
                server.control("stop extension")
                alice_cookie, left = self.open_subject(owners, server, context, alice_token)
                bob_cookie, right = self.open_subject(owners, server, context, bob_token)
                self.send_and_observe(left, right, alice, "synthetic before both restrictions", 0)
                self.send_and_observe(right, left, bob, "synthetic peer before both restrictions", 0)

                before_policy = self.file_state(path)
                self.publish_configuration(directory, original, restricted)
                server.control("apply authorization " + restricted.administrator.configuration_hash)
                self.assertEqual(self.file_state(path), before_policy)
                self.assertEqual(server._request("start extension"), "control_rejected policy_denied")
                self.send_and_observe(left, right, alice, "synthetic after capability restriction", 1)

                server.control("revoke credential " + alice)
                left.stream.settimeout(server_client.IO_SECONDS)
                try:
                    remaining = left.stream.recv(1)
                except ConnectionResetError:
                    pass
                else:
                    self.assertEqual(remaining, b"")
                left.close()
                self.assert_cookie_rejected(server.origin, context, alice_cookie)
                self.assert_credential_rejected(server.origin, context, alice_token)
                self.publish_configuration(directory, restricted, revoked)
                server.control("apply credentials " + revoked.administrator.configuration_hash)
                self.assertEqual(self.file_state(path), before_policy)
                self.send_and_observe(right, None, bob, "synthetic after durable credential revoke", 1)

                before_handoff = self.protected_files(directory, path)
                decision = server.prepare_approval("approve extension invoke", allow=True)
                server.retain(decision)
                self.assertEqual(self.protected_files(directory, path), before_handoff)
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
            self.assertEqual(self.protected_files(directory, path), before_handoff)

            # Construct the installed-new/pending checkpoint interruption stage
            # from the same real, pre-signed publication. This is an explicit
            # fixture, not evidence that the preceding process crashed there.
            self.write_checkpoint(directory, restricted, candidate=revoked)
            pending = self.protected_files(directory, path)
            for configuration in (original, restricted, revoked):
                for state_hash in (decision.previous_hash, decision.proposed_hash):
                    self.check_configuration(directory, configuration, path, state_hash, key,
                                             error="credential_checkpoint_pending")
            self.recover(directory, revoked, path, key, decision, error="credential_checkpoint_pending")
            self.assertEqual(self.protected_files(directory, path), pending)

            receipt = self.recover_configuration(directory, restricted, revoked)
            self.assertEqual(receipt, ("configuration_recovered " +
                                      revoked.administrator.configuration_hash + "\n").encode("ascii"))
            configured = self.protected_files(directory, path)
            self.assertEqual((configured[0], configured[2]), (pending[0], pending[2]))
            self.assertEqual(json.loads(configured[1][0]), {
                "phase": "ready", "root": revoked.trusted_key,
                "hash": revoked.administrator.configuration_hash,
            })
            self.assertEqual(self.recover_configuration(directory, restricted, revoked), receipt)
            self.assertEqual(self.protected_files(directory, path), configured)
            self.check_configuration(directory, restricted, path, decision.previous_hash, key,
                                     error="credential_checkpoint_mismatch")
            self.check_configuration(directory, revoked, path, decision.proposed_hash, key,
                                     error="authorization_state_mismatch")

            # The independently retained prospective state pin must be resolved
            # explicitly; a ready policy cannot acknowledge that other owner.
            self.recover(directory, revoked, path, key, decision)
            recovered = self.protected_files(directory, path)
            self.assertEqual(recovered[:2], configured[:2])
            self.assertEqual(recovered[2][0], decision.ciphertext.encode("ascii"))
            self.recover(directory, revoked, path, key, decision)
            self.assertEqual(self.protected_files(directory, path), recovered)
            for configuration in (original, restricted):
                self.check_configuration(directory, configuration, path, decision.proposed_hash, key,
                                         error="credential_checkpoint_mismatch")
            self.check_configuration(directory, revoked, path, decision.previous_hash, key,
                                     error="authorization_state_mismatch")
            self.check_configuration(directory, revoked, path, decision.proposed_hash, key)

            restarted = self.start_server(directory, revoked, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                # Starting an extension first checks the application's live
                # view. Neither saved Allow has started that application.
                self.assertEqual(restarted._request("start extension"), "control_rejected plugin_disabled")
                self.assertEqual(restarted.status()["extension"]["call_error"], "policy_denied")
                self.assert_approval_rejected_by_policy(restarted)
                # Saved Allow records the administrator's choice, including a
                # fresh choice rejected by today's Host ceiling. It is no grant.
                self.assertNotEqual(restarted.state_hash, decision.proposed_hash)
                self.assertEqual(restarted._request("start extension"), "control_rejected plugin_disabled")
                self.assertEqual(restarted.status()["extension"]["call_error"], "policy_denied")
                self.assert_credential_rejected(restarted.origin, context, alice_token)
                for cookie in (alice_cookie, bob_cookie):
                    self.assert_cookie_rejected(restarted.origin, context, cookie)
                self.approve_and_start(restarted)
                self.assertEqual(restarted._request("start extension"), "control_rejected policy_denied")
                _, fresh = self.open_subject(owners, restarted, context, bob_token)
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.assertEqual(fresh.snapshot["requestFloor"], 0)
                self.send_and_observe(fresh, None, bob, "synthetic after separate recoveries and fresh consent", 0)
                self.assertEqual(restarted.metrics()["accepted"], 1)
                self.assertEqual(self.protected_files(directory, path)[:2], recovered[:2])
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
