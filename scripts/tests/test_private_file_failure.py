"""Real child-local partial writes, owned cleanup and explicit recovery.

RLIMIT_FSIZE produces EFBIG while writing a private temporary file. This is
write-failure evidence, not an injected delayed-close or filesystem-sync fault.
"""
import hashlib
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts.tests import test_authorization_state as durable


if os.name == "posix":
    import resource
else:
    resource = None


FILE_LIMIT = 304  # Half of a complete 608-byte encrypted Startup snapshot.
LIMITED_LAUNCHER = f"""
import os, resource, signal, sys
resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
_, hard = resource.getrlimit(resource.RLIMIT_FSIZE)
resource.setrlimit(resource.RLIMIT_FSIZE, ({FILE_LIMIT}, hard))
assert resource.getrlimit(resource.RLIMIT_FSIZE)[0] == {FILE_LIMIT}
os.execv(sys.argv[1], sys.argv[1:])
"""


@unittest.skipUnless(resource is not None and hasattr(resource, "RLIMIT_FSIZE")
                     and hasattr(signal, "SIGXFSZ"), "private write faults require POSIX limits")
class PrivateFileFailureTests(durable._AuthorizationStateFixture):
    def limited_command(self, arguments, request, *, error):
        """Keep the original bounded command owner; only its exec child is limited."""
        create = subprocess.Popen

        def launch(command, *positional, **options):
            self.assertEqual(command[0], str(durable.SERVER))
            return create([sys.executable, "-I", "-c", LIMITED_LAUNCHER, *command],
                          *positional, **options)

        with patch.object(subprocess, "Popen", side_effect=launch):
            return self.command(arguments, request, error=error)

    def test_partial_create_and_replace_preserve_current_then_fresh_owners_recover(self):
        original_file_limit = resource.getrlimit(resource.RLIMIT_FSIZE)
        original_core_limit = resource.getrlimit(resource.RLIMIT_CORE)
        original_signal = signal.getsignal(signal.SIGXFSZ)
        if any(limit != resource.RLIM_INFINITY and limit < 2144
               for limit in original_file_limit):
            self.skipTest("controller file limit cannot host an unlimited successor's state")
        self.addCleanup(lambda: self.assertEqual(
            resource.getrlimit(resource.RLIMIT_FSIZE), original_file_limit))
        self.addCleanup(lambda: self.assertEqual(
            resource.getrlimit(resource.RLIMIT_CORE), original_core_limit))
        self.addCleanup(lambda: self.assertEqual(
            signal.getsignal(signal.SIGXFSZ), original_signal))

        with tempfile.TemporaryDirectory(prefix="ekdys-private-write-failure-") as temporary, \
                tempfile.TemporaryFile() as diagnostic:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            custody = directory / "custody"
            custody.mkdir(mode=0o700)
            retained, destination = custody / "retained.enc", custody / "received.enc"
            deployment = secrets.token_hex(16)
            wrapping_key = bytearray(secrets.token_bytes(32))
            key_frame = bytearray(wrapping_key)
            key_frame.extend(data_key)

            def seal_arguments(path):
                return ["--seal-startup-credentials", str(path), deployment,
                        configuration.trusted_key, configuration.administrator.configuration_hash,
                        state_id, state_hash]

            def seal_receipt(path):
                selected = hashlib.sha256(path.read_bytes()).hexdigest()
                return ("startup_credentials_sealed " + selected + "\n").encode("ascii")

            controls = (directory / "credentials.json", directory / "checkpoint/current.json", state)
            try:
                output = self.command(seal_arguments(retained), key_frame)
                self.assertEqual(output, seal_receipt(retained))
                original = tuple(self.file_state(path) for path in (*controls, retained))
                self.assertEqual(self.limited_command(
                    seal_arguments(destination), key_frame, error="startup_credentials_failed"), b"")
                self.assertFalse(destination.exists())
                self.assertEqual(sorted(path.name for path in custody.iterdir()), [retained.name])
                self.assertEqual(tuple(self.file_state(path) for path in (*controls, retained)), original)

                output = self.command(seal_arguments(destination), key_frame)
                self.assertEqual(output, seal_receipt(destination))
                self.assertEqual(destination.stat().st_size, 608)
                self.assertEqual(destination.stat().st_mode & 0o777, 0o600)
                self.assertEqual(destination.stat().st_nlink, 1)
                received = self.file_state(destination)
                self.assertEqual(self.command(seal_arguments(destination), key_frame), output)
                self.assertEqual(self.file_state(destination), received)
                self.assertEqual(tuple(self.file_state(path) for path in (*controls, retained)), original)
            finally:
                key_frame[:] = bytes(len(key_frame))
                wrapping_key[:] = bytes(len(wrapping_key))

            # Generate an actual authorized successor, then lose its ACK. The
            # prepared candidate is retained in memory; the live owner must not
            # commit it merely because the controller chose Allow.
            server = self.start_server(directory, configuration, data_key, state, state_hash,
                                       diagnostic=diagnostic)
            process = server.process
            try:
                self.assert_locked(server)
                self.unlock(server, state_hash, state)
                decision = server.prepare_approval("approve app", allow=True)
                before = tuple(self.file_state(path) for path in (*controls, retained, destination))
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
            self.assertEqual(tuple(self.file_state(path) for path in (*controls, retained, destination)), before)

            arguments = self.state_command(
                directory, configuration, "--recover-authorization-state", state,
                decision.previous_hash, decision.proposed_hash)
            recovery_frame = bytearray(data_key)
            recovery_frame.extend(decision.ciphertext.encode("ascii"))
            try:
                self.assertEqual(self.limited_command(
                    arguments, recovery_frame, error="authorization_state_failed"), b"")
                self.assertEqual(tuple(self.file_state(path) for path in (*controls, retained, destination)),
                                 before)
                self.assertEqual(sorted(path.name for path in state.parent.iterdir()), [state.name])
                self.assertEqual(sorted(path.name for path in custody.iterdir()),
                                 sorted((retained.name, destination.name)))

                expected = ("authorization_state_recovered " + decision.proposed_hash + "\n").encode("ascii")
                self.assertEqual(self.command(arguments, recovery_frame), expected)
                self.assertEqual(state.read_bytes(), decision.ciphertext.encode("ascii"))
                self.assertNotEqual(state.stat().st_ino, before[2][1])
                recovered = self.file_state(state)
                self.assertEqual(self.command(arguments, recovery_frame), expected)
                self.assertEqual(self.file_state(state), recovered)
                self.assertEqual(tuple(self.file_state(path) for path in (
                    controls[0], controls[1], retained, destination)),
                    (before[0], before[1], before[3], before[4]))
            finally:
                recovery_frame[:] = bytes(len(recovery_frame))

            restarted = self.start_server(directory, configuration, data_key, state, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.approve_and_start(restarted)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
