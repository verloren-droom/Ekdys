"""Recovery root handoff through authenticated records and fresh TLS/WSS business."""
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


credentials = records.credentials


@unittest.skipUnless(os.name == "posix", "provider roots require private POSIX files and pipes")
class ProviderRootFlowTests(records._ProviderRecordFixture):
    check_credentials = credentials.StartupCredentialsFlowTests.check_credentials
    start_credentials_server = credentials.StartupCredentialsFlowTests.start_credentials_server

    def recovery_command(self, mode, source, record, master, *, destination=None, suffix=b""):
        """Answer the real fresh Recovery challenge with an authenticated fetch."""
        arguments = [mode, "--startup-provider", record.public_key, str(source),
                     record.snapshot_hash, record.deployment]
        if destination is not None:
            arguments.append(str(destination))
        deadline = time.monotonic() + 5
        nonce = None
        with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
            def exchange(process):
                nonlocal nonce
                provider_exchange.wait_challenge(process, output, deadline, 1024)
                captured = os.pread(output.fileno(), 1025, 0)
                self.assertLessEqual(len(captured), 1024)
                lines = [line[:-1] for line in captured.splitlines(keepends=True)
                         if line.startswith(provider_exchange.REQUEST) and line.endswith(b"\n")]
                self.assertEqual(len(lines), 1)
                query = provider_exchange.request_bytes(lines[0])
                self.assertEqual(query[8], 5)
                self.assertEqual(query[16:48].hex(), record.snapshot_hash)
                self.assertEqual(query[48:80], hashlib.sha256(bytes.fromhex(record.deployment)).digest())
                nonce = query[80:112]
                response = self.fetch(record, master, query, timeout=records._remaining(deadline))
                frame = None
                try:
                    frame = records._input(response, suffix)
                    process.communicate(input=frame, timeout=records._remaining(deadline))
                finally:
                    response[:] = bytes(len(response))
                    if frame is not None:
                        frame[:] = bytes(len(frame))

            _, code, outlived = records.subjects.run_process_group(
                [str(records.durable.SERVER), *arguments], exchange, cwd=records.durable.ROOT,
                stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
            )
            self.assertFalse(outlived, "provider_root_child_outlived_owner")
            self.assertEqual(code, 0)
            output.seek(0)
            diagnostic.seek(0)
            captured, stderr = output.read(1025), diagnostic.read(1025)
            self.assertLessEqual(len(captured), 1024)
            self.assertTrue(stderr == b"", "provider_root_recovery_diagnostic")
        self.assertEqual(provider_exchange.captured_challenge(captured), nonce)
        return provider_exchange.normalized(captured), nonce

    def replace_root(self, source, destination, snapshot_hash, old_master, new_master, root,
                     *, error=None, stdout_file=None):
        output = self.provider_command(
            ["--replace-root", source.path, source.record_hash, source.deployment,
             destination, snapshot_hash], records._input(old_master, new_master, root),
            error=error, stdout_file=stdout_file,
        )
        try:
            if error is not None:
                return None
            return self.record_receipt(
                destination, source.deployment, snapshot_hash, output, "provider_record_root_replaced",
                source.public_key, (old_master, new_master, root), source.caller_key, source.purposes,
            )
        finally:
            output[:] = bytes(len(output))

    def test_replaced_recovery_root_survives_lost_receipt_and_recovers_without_normal_startup(self):
        wrap, new_wrap, old_root, new_root, master, new_master = (
            bytearray(secrets.token_bytes(32)) for _ in range(6)
        )
        seed = bytearray.fromhex(records.TEST_SEED)
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-root-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
                deployment = secrets.token_hex(16)
                startup = self.credentials_directory(directory) / "startup.enc"
                startup_hash = self.seal_credentials(
                    directory, state, startup, deployment, configuration, state_id,
                    state_hash, wrap, data_key,
                )
                for name in ("old-recovery", "new-recovery", "old-provider", "new-provider", "restored"):
                    (directory / name).mkdir(mode=0o700)
                old_recovery = directory / "old-recovery/recovery.enc"
                new_recovery = directory / "new-recovery/recovery.enc"
                restored = directory / "restored/startup.enc"
                preparation = credentials.provider_response(startup_hash, deployment, wrap, purpose=4)
                preparation.extend(old_root)
                try:
                    prepared = self.command([
                        "--prepare-startup-recovery", str(startup), startup_hash, deployment, str(old_recovery),
                    ], preparation)
                finally:
                    preparation[:] = bytes(len(preparation))
                old_hash = hashlib.sha256(old_recovery.read_bytes()).hexdigest()
                self.assertEqual(prepared, f"startup_recovery_prepared {old_hash}\n".encode("ascii"))
                record = self.seal_record(
                    directory / "old-provider/record.enc", deployment, old_hash,
                    master, seed, old_root, purposes="recovery",
                )
                seed[:] = bytes(len(seed))
                verified, first_nonce = self.recovery_command(
                    "--verify-startup-recovery", old_recovery, record, master,
                )
                self.assertEqual(verified, f"startup_recovery_verified {old_hash}\n".encode("ascii"))
                rewrapped, rotation_nonce = self.recovery_command(
                    "--rewrap-startup-recovery", old_recovery, record, master,
                    destination=new_recovery, suffix=new_root,
                )
                new_hash = hashlib.sha256(new_recovery.read_bytes()).hexdigest()
                self.assertNotEqual(new_hash, old_hash)
                self.assertEqual(rewrapped, f"startup_recovery_rewrapped {new_hash}\n".encode("ascii"))
                self.assertEqual(new_recovery.stat().st_mode & 0o777, 0o600)
                self.assertEqual(new_recovery.stat().st_nlink, 1)
                protected = self.protected_files(directory, state)
                retained = [(path, self.file_state(path)) for path in (startup, old_recovery, new_recovery,
                                                                      record.path)]

                def assert_retained():
                    self.assertEqual(self.protected_files(directory, state), protected)
                    for path, before in retained:
                        self.assertEqual(self.file_state(path), before)

                destination = directory / "new-provider/record.enc"
                arguments = ["--replace-root", record.path, record.record_hash, deployment,
                             destination, new_hash]
                help_output = self.provider_command(["--help-root"])
                try:
                    self.assertLessEqual(len(help_output), 1024)
                    self.assertIn(b"--replace-root SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH",
                                  help_output)
                    self.assertIn(b"old_master32+new_master32+new_root32", help_output)
                finally:
                    help_output[:] = bytes(len(help_output))
                for size in (95, 97):
                    frame = records._input(master, new_master, new_root)
                    if size == 95:
                        del frame[-1]
                    else:
                        frame.append(0)
                    refused = self.provider_command(arguments, frame, error="invalid_provider_record_input")
                    refused[:] = bytes(len(refused))
                    self.assertFalse(destination.exists())
                    assert_retained()

                # Losing the receipt must not turn an installed ciphertext into
                # a retry with a new identity, root, or local file owner.
                reader, writer = os.pipe()
                os.close(reader)
                with os.fdopen(writer, "wb", buffering=0) as broken_output:
                    self.replace_root(record, destination, new_hash, master, new_master, new_root,
                                      error="provider_record_unknown", stdout_file=broken_output)
                installed = self.file_state(destination)
                replacement = self.replace_root(record, destination, new_hash, master, new_master, new_root)
                self.assertEqual(self.file_state(destination), installed)
                self.assertEqual(replacement.public_key, record.public_key)
                self.assertEqual(replacement.caller_key, record.caller_key)
                self.assertEqual(replacement.purposes, "recovery")
                self.replace_root(record, destination, new_hash, master, new_master, new_root)
                self.assertEqual(self.file_state(destination), installed)
                assert_retained()

                # Independent caller approval permits these probes, while the
                # authenticated record still refuses the wrong binding/purpose.
                for selected, key, query, error in (
                    (replace(record, snapshot_hash=new_hash), master,
                     records._request(deployment, new_hash, purpose=5), "provider_record_request"),
                    (replacement, master, records._request(deployment, new_hash, purpose=5),
                     "provider_record_integrity"),
                    (replace(replacement, purposes="startup"), new_master,
                     records._request(deployment, new_hash), "provider_record_request"),
                ):
                    refused = self.fetch(selected, key, query, error=error)
                    refused[:] = bytes(len(refused))
                    self.assertEqual(self.file_state(destination), installed)
                    assert_retained()
                wrong_response = credentials.provider_response(new_hash, deployment, old_root, purpose=5)
                try:
                    self.assertEqual(self.command([
                        "--verify-startup-recovery", "--startup-provider", record.public_key,
                        str(new_recovery), new_hash, deployment,
                    ], wrong_response, error="startup_credentials_integrity"), b"")
                finally:
                    wrong_response[:] = bytes(len(wrong_response))
                verified, replaced_nonce = self.recovery_command(
                    "--verify-startup-recovery", new_recovery, replacement, new_master,
                )
                self.assertEqual(verified, f"startup_recovery_verified {new_hash}\n".encode("ascii"))
                self.assertEqual(len({first_nonce, rotation_nonce, replaced_nonce}), 3)
                assert_retained()

                # The new record supplies the actual recovery root after loss
                # of normal startup and its wrap; the old recovery stays intact.
                startup.unlink()
                wrap[:] = bytes(len(wrap))
                recovered, recovery_nonce = self.recovery_command(
                    "--recover-startup-credentials", new_recovery, replacement, new_master,
                    destination=restored, suffix=new_wrap,
                )
                restored_hash = hashlib.sha256(restored.read_bytes()).hexdigest()
                self.assertEqual(recovered, f"startup_credentials_recovered {restored_hash}\n".encode("ascii"))
                self.assertEqual(len({first_nonce, rotation_nonce, replaced_nonce, recovery_nonce}), 4)
                self.check_credentials(directory, state, restored, restored_hash, deployment, new_wrap)
                self.assertEqual(self.protected_files(directory, state), protected)
                context = self.tls_context(directory)
                server = self.start_credentials_server(
                    directory, configuration, state, state_hash, restored, restored_hash, deployment, new_wrap,
                )
                process = server.process
                try:
                    self.assert_locked(server)
                    self.unlock(server, state_hash, state)
                    self.assertEqual(server._request("start app"), "control_rejected permission_denied")
                    self.approve_and_start(server)
                    _, subject = self.open_subject(owners, server, context, configuration.tokens[0])
                    self.send_and_observe(subject, None, "subject:alice", "synthetic after root handoff", 0)
                    subject.close()
                    server.shutdown()
                finally:
                    server.close()
                self.assert_stopped(server, process)
                self.assertFalse(startup.exists())
                self.assertEqual(self.file_state(destination), installed)
                for path, before in retained[1:]:
                    self.assertEqual(self.file_state(path), before)
        finally:
            for secret in (wrap, new_wrap, old_root, new_root, master, new_master, seed):
                secret[:] = bytes(len(secret))
