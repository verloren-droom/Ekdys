"""Protected offline history checks preserve the selected current files."""
import os
from pathlib import Path
import secrets
import tempfile
import unittest

from scripts.tests import test_startup_credentials as credentials


durable = credentials.durable


@unittest.skipUnless(os.name == "posix", "history verification requires private POSIX files and pipes")
class AuthorizationHistoryFlowTests(durable._AuthorizationStateFixture):
    # Reuse setup operations without rediscovering the existing TLS journeys.
    credentials_directory = staticmethod(credentials.StartupCredentialsFlowTests.credentials_directory)
    protected_files = credentials.StartupCredentialsFlowTests.protected_files
    seal_arguments = staticmethod(credentials.StartupCredentialsFlowTests.seal_arguments)
    seal_credentials = credentials.StartupCredentialsFlowTests.seal_credentials

    @staticmethod
    def history_arguments(directory, state, snapshot, snapshot_hash, deployment, archives=()):
        return ["--verify-authorization-history", "--startup-credentials", str(snapshot),
                snapshot_hash, deployment, str(state), str(directory / "credentials.json"),
                str(directory / "checkpoint/current.json"), *map(str, archives)]

    def test_empty_archive_chain_is_read_only_and_provider_refusal_never_changes_its_authority(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-history-provider-") as temporary:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            wrapping_key, deployment = secrets.token_bytes(32), secrets.token_hex(16)
            snapshot = self.credentials_directory(directory) / "startup.enc"
            snapshot_hash = self.seal_credentials(
                directory, state, snapshot, deployment, configuration, state_id,
                state_hash, wrapping_key, data_key,
            )
            arguments = self.history_arguments(directory, state, snapshot, snapshot_hash, deployment)
            before = self.protected_files(directory, state), self.file_state(snapshot)
            expected = f"authorization_history_verified 1 0 0 {state_hash}\n".encode("ascii")

            def verify(request, *, error=None):
                output = self.command(arguments, request, error=error)
                self.assertEqual(output, expected if error is None else b"")
                self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot)), before)
                for secret in (wrapping_key, data_key):
                    self.assertNotIn(secret, output)
                    self.assertNotIn(secret.hex().encode("ascii"), output)

            response = credentials.provider_response(snapshot_hash, deployment, wrapping_key, purpose=4)
            try:
                verify(response)
                for purpose in (1, 2, 3, 5):
                    with self.subTest(purpose=purpose):
                        wrong_purpose = credentials.provider_response(
                            snapshot_hash, deployment, wrapping_key, purpose=purpose,
                        )
                        try:
                            verify(wrong_purpose, error="startup_provider_purpose")
                        finally:
                            wrong_purpose[:] = bytes(len(wrong_purpose))
                for status, error in ((2, "startup_provider_locked"),
                                      (3, "startup_provider_missing"),
                                      (4, "startup_provider_unavailable")):
                    with self.subTest(status=status):
                        refused = credentials.provider_response(
                            snapshot_hash, deployment, wrapping_key, purpose=4, status=status,
                        )
                        try:
                            verify(refused, error=error)
                        finally:
                            refused[:] = bytes(len(refused))
                verify(wrapping_key, error="invalid_startup_provider_response")
                response.append(0)
                verify(response, error="invalid_startup_provider_response")
                response.pop()
                verify(response)
            finally:
                response[:] = bytes(len(response))

    def test_public_pin_capacity_and_owner_location_errors_precede_provider_input(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-history-locations-") as temporary:
            directory = Path(temporary)
            configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
            wrapping_key, deployment = secrets.token_bytes(32), secrets.token_hex(16)
            snapshot = self.credentials_directory(directory) / "startup.enc"
            snapshot_hash = self.seal_credentials(
                directory, state, snapshot, deployment, configuration, state_id,
                state_hash, wrapping_key, data_key,
            )
            before = self.protected_files(directory, state), self.file_state(snapshot)

            def refuse(arguments, error):
                # EOF without any key distinguishes public rejection from a
                # later frame error; the selected files must retain identity.
                self.assertEqual(self.command(arguments, b"", error=error), b"")
                self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot)), before)

            refuse(self.history_arguments(directory, state, snapshot, "invalid", deployment),
                   "invalid_startup_credentials_hash")
            refuse(self.history_arguments(directory, state, snapshot, snapshot_hash, "0" * 32),
                   "invalid_startup_credentials_deployment")
            for owner in (state.parent, directory, directory / "checkpoint", snapshot.parent):
                with self.subTest(owner=owner.name):
                    archive = owner / "archive.enc"
                    refuse(self.history_arguments(directory, state, snapshot, snapshot_hash, deployment,
                                                  (archive,)), "authorization_archive_invalid_target")
                    self.assertFalse(archive.exists())

            first, second = directory / "archives", directory / "other-archives"
            first.mkdir(mode=0o700)
            second.mkdir(mode=0o700)
            refuse(self.history_arguments(directory, state, snapshot, snapshot_hash, deployment,
                                          (first / "first.enc", second / "second.enc")),
                   "authorization_history_invalid_target")
            refuse(self.history_arguments(directory, state, snapshot, snapshot_hash, deployment,
                                          (first / "segment.enc",) * 257), "authorization_history_capacity")
            self.assertEqual(list(first.iterdir()), [])
            self.assertEqual(list(second.iterdir()), [])

            # Correcting the public request uses the same independently chosen
            # snapshot and current pin; no repaired or learned expectation.
            response = credentials.provider_response(snapshot_hash, deployment, wrapping_key, purpose=4)
            try:
                output = self.command(self.history_arguments(
                    directory, state, snapshot, snapshot_hash, deployment,
                ), response)
            finally:
                response[:] = bytes(len(response))
            self.assertEqual(output, f"authorization_history_verified 1 0 0 {state_hash}\n".encode("ascii"))
            self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot)), before)
