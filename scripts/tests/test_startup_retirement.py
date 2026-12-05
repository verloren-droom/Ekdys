"""Replacement recovery validation, local removal and explicit unknown confirmation."""
import fcntl
import hashlib
import os
from pathlib import Path
import secrets
import tempfile
import unittest

from scripts.tests import test_startup_credentials as credentials


durable = credentials.durable


@unittest.skipUnless(os.name == "posix", "snapshot retirement requires private POSIX files and pipes")
class StartupRetirementFlowTests(durable._AuthorizationStateFixture):
    credentials_directory = staticmethod(credentials.StartupCredentialsFlowTests.credentials_directory)
    protected_files = credentials.StartupCredentialsFlowTests.protected_files
    seal_arguments = staticmethod(credentials.StartupCredentialsFlowTests.seal_arguments)
    seal_credentials = credentials.StartupCredentialsFlowTests.seal_credentials
    credentials_arguments = staticmethod(credentials.StartupCredentialsFlowTests.credentials_arguments)
    check_credentials = credentials.StartupCredentialsFlowTests.check_credentials

    @staticmethod
    def retirement_arguments(directory, state, source, source_hash, deployment,
                             replacement, new_hash, obsolete, old_hash):
        return ["--retire-startup-snapshot", str(source), source_hash, deployment,
                str(replacement), new_hash, str(obsolete), old_hash, str(state),
                str(directory / "credentials.json"), str(directory / "checkpoint/current.json")]

    def prepare_recovery(self, source, source_hash, deployment, destination, wrapping_key, root):
        request = credentials.provider_response(source_hash, deployment, wrapping_key, purpose=4)
        request.extend(root)
        before = self.file_state(source)
        try:
            output = self.command(["--prepare-startup-recovery", str(source), source_hash,
                                   deployment, str(destination)], request)
        finally:
            request[:] = bytes(len(request))
        self.assertEqual(self.file_state(source), before)
        selected = hashlib.sha256(destination.read_bytes()).hexdigest()
        self.assertEqual(output, f"startup_recovery_prepared {selected}\n".encode("ascii"))
        return selected

    def test_lost_old_root_replacement_survives_unknown_removal_and_new_wrap_recovery(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-recovery-retirement-") as temporary:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            wrapping_key = bytearray(secrets.token_bytes(32))
            deployment = secrets.token_hex(16)
            source = self.credentials_directory(directory) / "startup.enc"
            source_hash = self.seal_credentials(directory, state, source, deployment, configuration,
                                                state_id, state_hash, wrapping_key, data_key)
            for name in ("obsolete", "replacement", "restored"):
                (directory / name).mkdir(mode=0o700)
            obsolete, replacement = directory / "obsolete/startup.enc", directory / "replacement/startup.enc"
            old_root = bytearray(secrets.token_bytes(32))
            old_hash = self.prepare_recovery(source, source_hash, deployment, obsolete, wrapping_key, old_root)
            old_root[:] = bytes(len(old_root))
            recovery_root = secrets.token_bytes(32)
            new_hash = self.prepare_recovery(source, source_hash, deployment, replacement,
                                             wrapping_key, recovery_root)
            arguments = self.retirement_arguments(directory, state, source, source_hash, deployment,
                                                   replacement, new_hash, obsolete, old_hash)
            retained = [(path, self.file_state(path)) for path in (source, replacement, state,
                         directory / "credentials.json", directory / "checkpoint/current.json")]
            old_before = self.file_state(obsolete)

            # A refused provider never reaches deletion, even with a correctly
            # sized remainder. No root or private payload appears in output.
            for status, error in ((2, "startup_provider_locked"), (3, "startup_provider_missing"),
                                  (4, "startup_provider_unavailable")):
                response = credentials.provider_response(source_hash, deployment, wrapping_key,
                                                         purpose=4, status=status)
                response.extend(recovery_root)
                try:
                    self.assertEqual(self.command(arguments, response, error=error), b"")
                finally:
                    response[:] = bytes(len(response))
                self.assertEqual(self.file_state(obsolete), old_before)

            request = credentials.provider_response(source_hash, deployment, wrapping_key, purpose=4)
            request.extend(recovery_root)
            try:
                # The reader closes after the signed challenge exchange, so a
                # successful local unlink loses its final receipt. Exact
                # confirmation must reauthenticate current and replacement.
                self.broken_output(arguments, request, "startup_credentials_unknown")
                self.assertFalse(obsolete.exists())
                self.assertEqual(self.command(arguments, request),
                                 f"startup_snapshot_retired {old_hash} {new_hash}\n".encode("ascii"))
                for path, before in retained:
                    self.assertEqual(self.file_state(path), before)

                held = replacement.with_suffix(".held")
                replacement.rename(held)
                self.assertEqual(self.command(arguments, request, error="startup_credentials_unavailable"), b"")
                held.rename(replacement)
                self.assertEqual(self.command(arguments, request),
                                 f"startup_snapshot_retired {old_hash} {new_hash}\n".encode("ascii"))
            finally:
                request[:] = bytes(len(request))

            source.unlink()
            wrapping_key[:] = bytes(len(wrapping_key))
            new_wrap = secrets.token_bytes(32)
            response = credentials.provider_response(new_hash, deployment, recovery_root, purpose=5)
            response.extend(new_wrap)
            restored = directory / "restored/startup.enc"
            try:
                output = self.command(["--recover-startup-credentials", str(replacement), new_hash,
                                       deployment, str(restored)], response)
            finally:
                response[:] = bytes(len(response))
            restored_hash = hashlib.sha256(restored.read_bytes()).hexdigest()
            self.assertEqual(output, f"startup_credentials_recovered {restored_hash}\n".encode("ascii"))
            self.check_credentials(directory, state, restored, restored_hash, deployment, new_wrap)
            self.assertFalse(source.exists())
            self.assertFalse(obsolete.exists())
            self.assertEqual(self.file_state(replacement), retained[1][1])

    def test_public_admission_frames_and_competing_snapshot_owners_preserve_the_old_recovery(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-recovery-retirement-refusal-") as temporary:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            wrap, root, deployment = secrets.token_bytes(32), secrets.token_bytes(32), secrets.token_hex(16)
            source = self.credentials_directory(directory) / "startup.enc"
            source_hash = self.seal_credentials(directory, state, source, deployment, configuration,
                                                state_id, state_hash, wrap, data_key)
            for name in ("obsolete", "replacement"):
                (directory / name).mkdir(mode=0o700)
            obsolete, replacement = directory / "obsolete/startup.enc", directory / "replacement/startup.enc"
            old_hash = self.prepare_recovery(source, source_hash, deployment, obsolete,
                                             wrap, secrets.token_bytes(32))
            new_hash = self.prepare_recovery(source, source_hash, deployment, replacement, wrap, root)
            arguments = self.retirement_arguments(directory, state, source, source_hash, deployment,
                                                   replacement, new_hash, obsolete, old_hash)
            protected = [source, replacement, obsolete, state, directory / "credentials.json",
                         directory / "checkpoint/current.json"]
            retained = [self.file_state(path) for path in protected]

            def refuse(selected, request, error):
                self.assertEqual(self.command(selected, request, error=error), b"")
                self.assertEqual([self.file_state(path) for path in protected], retained)

            for index, value, error in ((2, "invalid", "invalid_startup_credentials_hash"),
                                        (3, "0" * 32, "invalid_startup_credentials_deployment"),
                                        (7, new_hash, "startup_credentials_invalid_target")):
                changed = arguments.copy()
                changed[index] = value
                refuse(changed, b"", error)
            for index in (4, 6):
                changed = arguments.copy()
                changed[index] = str(source.parent / "another.enc")
                refuse(changed, b"", "startup_credentials_invalid_target")
            for owner in (state.parent, directory, directory / "checkpoint"):
                changed = arguments.copy()
                changed[6] = str(owner / "obsolete.enc")
                refuse(changed, b"", "startup_credentials_invalid_target")

            for purpose in (1, 2, 3, 5):
                response = credentials.provider_response(source_hash, deployment, wrap, purpose=purpose)
                response.extend(root)
                try:
                    refuse(arguments, response, "startup_provider_purpose")
                finally:
                    response[:] = bytes(len(response))
            frame = credentials.provider_response(source_hash, deployment, wrap, purpose=4)
            try:
                refuse(arguments, frame + root[:-1], "invalid_authorization_key")
                refuse(arguments, frame + root + b"\x00", "invalid_authorization_key")
                refuse(arguments, frame + wrap, "startup_credentials_key_reuse")
                for owner in (source.parent, replacement.parent, obsolete.parent):
                    descriptor = os.open(owner, os.O_RDONLY)
                    try:
                        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        refuse(arguments, frame + root, "startup_credentials_busy")
                    finally:
                        os.close(descriptor)
            finally:
                frame[:] = bytes(len(frame))
            response = credentials.provider_response(source_hash, deployment, wrap, purpose=4)
            response.extend(root)
            try:
                self.assertEqual(self.command(arguments, response),
                                 f"startup_snapshot_retired {old_hash} {new_hash}\n".encode("ascii"))
            finally:
                response[:] = bytes(len(response))
            self.assertFalse(obsolete.exists())
            for path, before in zip(protected, retained):
                if path != obsolete:
                    self.assertEqual(self.file_state(path), before)
