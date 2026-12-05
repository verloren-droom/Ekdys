"""Authenticated snapshot selection after committed state and fresh Host approval."""
from contextlib import ExitStack
from dataclasses import replace
import hashlib
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
import unittest

from scripts.tests import provider_exchange
from scripts.tests import test_provider_record as records


class _ProviderSnapshotFixture(records._ProviderRecordFixture):
    def update_record(self, source, destination, snapshot_hash, old_master, new_master,
                      *, error=None, stdout_file=None):
        # The only secret input is the two external masters. The authenticated
        # source owns the existing response seed, root and all other policy.
        output = self.provider_command(
            ["--update-snapshot", source.path, source.record_hash, source.deployment,
             destination, snapshot_hash],
            records._input(old_master, new_master), error=error, stdout_file=stdout_file,
        )
        try:
            if error is not None:
                return None
            return self.record_receipt(
                destination, source.deployment, snapshot_hash, output,
                "provider_record_snapshot_updated", source.public_key,
                (old_master, new_master), source.caller_key, source.purposes,
            )
        finally:
            output[:] = bytes(len(output))

    def update_startup_expectations(self, directory, state, source, destination,
                                    record, master, configuration, state_hash):
        """Authorize the real Maintenance request using the original record."""
        protected = self.protected_files(directory, state)
        source_before = self.file_state(source)
        record_before = self.file_state(record.path)
        arguments = [
            "--update-startup-expectations", "--startup-provider", record.public_key,
            str(source), record.snapshot_hash, record.deployment, str(destination),
            configuration.administrator.configuration_hash, state_hash,
        ]
        deadline = time.monotonic() + 5
        with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
            def exchange(process):
                provider_exchange.wait_challenge(process, output, deadline, 1024)
                capture = os.pread(output.fileno(), 1025, 0)
                self.assertLessEqual(len(capture), 1024)
                lines = [line[:-1] for line in capture.splitlines(keepends=True)
                         if line.startswith(provider_exchange.REQUEST) and line.endswith(b"\n")]
                self.assertEqual(len(lines), 1)
                query = provider_exchange.request_bytes(lines[0])
                self.assertEqual(query[8], 4)
                self.assertEqual(query[16:48].hex(), record.snapshot_hash)
                response = self.supply(record, master, query, timeout=records._remaining(deadline))
                try:
                    process.communicate(input=response, timeout=records._remaining(deadline))
                finally:
                    response[:] = bytes(len(response))

            _, code, outlived = records.subjects.run_process_group(
                [str(records.durable.SERVER), *arguments], exchange, cwd=records.durable.ROOT,
                stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
            )
            self.assertFalse(outlived)
            self.assertEqual(code, 0)
            output.seek(0)
            diagnostic.seek(0)
            captured, stderr = output.read(1025), diagnostic.read(1025)
            self.assertLessEqual(len(captured), 1024)
            self.assertTrue(stderr == b"", "provider_snapshot_update_diagnostic")
        encoded = destination.read_bytes()
        self.assertEqual(len(encoded), 608)
        self.assertTrue(records.server_fixture._lower_hex(encoded.decode("ascii"), 608))
        snapshot_hash = hashlib.sha256(encoded).hexdigest()
        self.assertEqual(provider_exchange.normalized(captured),
                         ("startup_credentials_updated " + snapshot_hash + "\n").encode("ascii"))
        self.assertEqual(destination.stat().st_mode & 0o777, 0o600)
        self.assertEqual(destination.stat().st_nlink, 1)
        self.assertEqual(self.file_state(source), source_before)
        self.assertEqual(self.file_state(record.path), record_before)
        self.assertEqual(self.protected_files(directory, state), protected)
        return snapshot_hash


@unittest.skipUnless(os.name == "posix", "snapshot records require private POSIX files and pipes")
class ProviderSnapshotFlowTests(_ProviderSnapshotFixture):
    def test_committed_expectations_update_preserves_root_policy_and_requires_fresh_host_approval(self):
        master, new_master, root = (bytearray(secrets.token_bytes(32)) for _ in range(3))
        seed = bytearray.fromhex(records.TEST_SEED)
        replay = None
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-snapshot-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, initial_hash = self.fixture(directory)
                deployment = secrets.token_hex(16)
                source_snapshot = self.credentials_directory(directory) / "initial.enc"
                initial_snapshot_hash = self.seal_credentials(
                    directory, state, source_snapshot, deployment, configuration, state_id,
                    initial_hash, root, data_key,
                )
                source_directory = directory / "provider"
                destination_directory = directory / "updated-provider"
                updated_custody = directory / "updated-custody"
                for path in (source_directory, destination_directory, updated_custody):
                    path.mkdir(mode=0o700)
                record = self.seal_record(
                    source_directory / "record.enc", deployment, initial_snapshot_hash,
                    master, seed, root, purposes="startup,maintenance",
                )
                context = self.tls_context(directory)
                server = self.start_record_server(
                    directory, configuration, state, initial_hash, source_snapshot, record, master, supply=True,
                )
                process = server.process
                try:
                    self.assert_locked(server)
                    self.unlock(server, initial_hash, state)
                    self.approve_and_start(server)
                    alice_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                    bob_cookie, right = self.open_subject(owners, server, context, configuration.tokens[1])
                    self.send_and_observe(left, right, "subject:alice", "synthetic before snapshot update", 0)
                    self.send_and_observe(right, left, "subject:bob", "synthetic peer before snapshot update", 0)
                    state_hash = server.state_hash
                    left.close()
                    right.close()
                    server.shutdown()
                finally:
                    server.close()
                self.assert_stopped(server, process)

                # This updates the already authenticated startup snapshot. It
                # does not resupply its root, authorization key or signer seed.
                snapshot = updated_custody / "current.enc"
                snapshot_hash = self.update_startup_expectations(
                    directory, state, source_snapshot, snapshot, record, master, configuration, state_hash,
                )
                self.assertNotEqual(snapshot_hash, initial_snapshot_hash)
                source_before = self.file_state(record.path)
                snapshot_before = self.file_state(source_snapshot), self.file_state(snapshot)
                protected = self.protected_files(directory, state)

                def assert_unchanged():
                    self.assertEqual(self.file_state(record.path), source_before)
                    self.assertEqual((self.file_state(source_snapshot), self.file_state(snapshot)), snapshot_before)
                    self.assertEqual(self.protected_files(directory, state), protected)

                query = records._request(deployment, snapshot_hash)
                refused = self.supply(record, master, query, error="provider_call_selection")
                refused[:] = bytes(len(refused))
                refused = self.fetch(record, master, query, error="provider_record_request",
                                     unrestricted_test_signer=True)
                refused[:] = bytes(len(refused))
                assert_unchanged()

                destination = destination_directory / "record.enc"
                arguments = ["--update-snapshot", record.path, record.record_hash, deployment,
                             destination, snapshot_hash]
                usage_output = self.provider_command(["--help"])
                snapshot_help = self.provider_command(["--help-snapshot"])
                try:
                    self.assertLessEqual(len(usage_output), 1024)
                    self.assertIn(b"--help-snapshot", usage_output)
                    self.assertLessEqual(len(snapshot_help), 1024)
                    self.assertIn(b"--update-snapshot SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH",
                                  snapshot_help)
                    self.assertIn(b"old_master32+new_master32", snapshot_help)
                finally:
                    usage_output[:] = bytes(len(usage_output))
                    snapshot_help[:] = bytes(len(snapshot_help))

                # No bytes and no EOF: invalid public metadata must not wait
                # for any secret input or create a destination.
                for public_arguments, error in (
                    (arguments[:-1], "invalid_provider_record_arguments"),
                    ([*arguments[:2], "invalid", *arguments[3:]], "invalid_provider_record_hash"),
                    ([*arguments[:3], "0" * 32, *arguments[4:]], "invalid_provider_record_deployment"),
                    ([*arguments[:-1], "invalid"], "invalid_provider_record_snapshot"),
                    ([*arguments[:-1], "0" * 64], "invalid_provider_record_snapshot"),
                ):
                    refused = self.provider_command(public_arguments, error=error)
                    refused[:] = bytes(len(refused))
                    self.assertFalse(destination.exists())
                    assert_unchanged()
                with open(os.devnull, "rb") as ordinary_input:
                    refused = self.provider_command(arguments, stdin_file=ordinary_input,
                                                    error="provider_record_input_requires_pipe")
                    refused[:] = bytes(len(refused))
                for size in (63, 65):
                    frame = records._input(master, new_master)
                    if size == 63:
                        del frame[-1]
                    else:
                        frame.append(0)
                    refused = self.provider_command(arguments, frame, error="invalid_provider_record_input")
                    refused[:] = bytes(len(refused))
                    self.assertFalse(destination.exists())
                    assert_unchanged()
                for source, target, selected_hash, old_key, next_key, error in (
                    (record, destination, snapshot_hash, new_master, master, "provider_record_integrity"),
                    (record, destination, snapshot_hash, master, master, "provider_record_key_unchanged"),
                    (record, destination, initial_snapshot_hash, master, new_master,
                     "provider_record_snapshot_unchanged"),
                    (record, source_directory / "same-owner.enc", snapshot_hash, master, new_master,
                     "provider_record_invalid_target"),
                    (replace(record, record_hash="1" * 64), destination, snapshot_hash, master, new_master,
                     "provider_record_mismatch"),
                ):
                    with self.subTest(refusal=error):
                        self.update_record(source, target, selected_hash, old_key, next_key, error=error)
                        self.assertFalse(target.exists())
                        assert_unchanged()

                # An installation may succeed even when its receipt is lost.
                # The same authenticated transition confirms it without rewrite.
                read_descriptor, write_descriptor = os.pipe()
                os.close(read_descriptor)
                with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output:
                    self.update_record(record, destination, snapshot_hash, master, new_master,
                                       error="provider_record_unknown", stdout_file=broken_output)
                installed = self.file_state(destination)
                updated = self.update_record(record, destination, snapshot_hash, master, new_master)
                self.assertEqual(self.file_state(destination), installed)
                self.assertNotEqual(updated.record_hash, record.record_hash)
                self.assertEqual(updated.public_key, record.public_key)
                self.assertEqual(updated.caller_key, record.caller_key)
                self.assertEqual(updated.purposes, record.purposes)
                assert_unchanged()

                third = self.seal_record(destination_directory / "third.enc", deployment,
                                         secrets.token_hex(32), new_master, seed, root,
                                         purposes="startup,maintenance")
                third_before = self.file_state(third.path)
                self.update_record(record, third.path, snapshot_hash, master, new_master,
                                   error="provider_record_exists")
                self.assertEqual(self.file_state(third.path), third_before)
                for selected, selected_master, selected_hash in (
                    (record, master, initial_snapshot_hash), (updated, new_master, snapshot_hash),
                ):
                    for purpose in (1, 4):
                        response = self.supply(selected, selected_master,
                                               records._request(deployment, selected_hash, purpose=purpose))
                        try:
                            self.assertTrue(memoryview(response)[64:96] == memoryview(root),
                                            "provider_snapshot_update_changed_root")
                        finally:
                            response[:] = bytes(len(response))
                    refused = self.fetch(selected, selected_master,
                                         records._request(deployment, selected_hash, purpose=2),
                                         error="provider_record_request", unrestricted_test_signer=True)
                    refused[:] = bytes(len(refused))
                refused = self.fetch(updated, new_master, records._request(deployment, initial_snapshot_hash),
                                     error="provider_record_request", unrestricted_test_signer=True)
                refused[:] = bytes(len(refused))
                for selected, wrong_master in ((updated, master), (record, new_master)):
                    refused = self.fetch(selected, wrong_master,
                                         records._request(deployment, selected.snapshot_hash),
                                         error="provider_record_integrity")
                    refused[:] = bytes(len(refused))

                replay = self.check_backend(directory, state, snapshot, updated, new_master,
                                            retain=True, supply=True)
                self.check_backend(directory, state, snapshot, updated, new_master,
                                   replay=replay, error="startup_provider_challenge")
                assert_unchanged()
                self.assertEqual(self.file_state(destination), installed)
                restarted = self.start_record_server(
                    directory, configuration, state, state_hash, snapshot, updated, new_master, supply=True,
                )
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
                    self.send_and_observe(fresh_left, fresh_right, "subject:alice",
                                          "synthetic after snapshot update", 0)
                    self.send_and_observe(fresh_right, fresh_left, "subject:bob",
                                          "synthetic peer after snapshot update", 0)
                    fresh_left.close()
                    fresh_right.close()
                    restarted.shutdown()
                finally:
                    restarted.close()
                self.assert_stopped(restarted, restarted_process)
                self.assertEqual(self.file_state(record.path), source_before)
                self.assertEqual((self.file_state(source_snapshot), self.file_state(snapshot)), snapshot_before)
                self.assertEqual(self.file_state(destination), installed)
                self.assertEqual(self.file_state(third.path), third_before)
        finally:
            for secret in (master, new_master, root, seed, replay):
                if secret is not None:
                    secret[:] = bytes(len(secret))
