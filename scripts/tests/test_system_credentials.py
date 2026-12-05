"""Public custody management rejects unsupported platforms before secret input."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

from scripts.tests import test_provider_record as records


@unittest.skipUnless(os.name == "posix" and not sys.platform.startswith("linux"),
                     "this journey verifies the public non-Linux refusal")
class SystemCredentialManagementTests(records._ProviderRecordFixture):
    def test_public_validation_and_unsupported_custody_leave_sources_untouched_then_provider_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-system-cli-") as temporary:
            directory = Path(temporary)
            directory.chmod(0o700)
            credential = directory / "provider.cred"
            record = directory / "record.enc"
            record.write_bytes(b"public record placeholder; must never be opened")
            record.chmod(0o600)
            before = self.file_state(record)
            record_hash, deployment = "23" * 32, "47" * 16
            initial = ["--initialize-system", "5000", records.PROVIDER, credential,
                       "provider", record, record_hash, deployment, "7+11"]
            update = ["--update-system", *initial[1:], "59" * 32]
            help_output = self.provider_command(["--help-system"])
            main_help = self.provider_command(["--help"])
            try:
                self.assertLessEqual(len(help_output), 1024)
                self.assertLessEqual(len(main_help), 1024)
                self.assertIn(b"--initialize-system ", help_output)
                self.assertIn(b"--update-system ", help_output)
                self.assertIn(b"caller_seed32+master32+EOF", help_output)
                self.assertIn(b"--help-system", main_help)
            finally:
                help_output[:] = bytes(len(help_output))
                main_help[:] = bytes(len(main_help))
            invalid = [
                ([initial[0], "0", *initial[2:]], "invalid_provider_process_timeout"),
                ([*initial[:3], Path("relative.cred"), *initial[4:]], "invalid_system_credentials_path"),
                ([*initial[:4], "other/name", *initial[5:]], "invalid_system_credentials_name"),
                ([*initial[:5], Path("relative.enc"), *initial[6:]], "invalid_system_credentials_path"),
                ([*initial[:6], "0" * 64, *initial[7:]], "invalid_provider_record_hash"),
                ([*initial[:7], "0" * 32, initial[8]], "invalid_provider_record_deployment"),
                ([*update[:-1], "0" * 64], "invalid_system_credentials_hash"),
            ]
            for pcrs in ("", "00", "+7", "7+", "11+7", "7+7", "24", "7+SHA256", "7+011"):
                invalid.append(([*initial[:-1], pcrs], "invalid_system_credentials_pcrs"))
            # provider_command holds the empty stdin pipe open. Completion here
            # proves public validation/support refusal never waits for a key.
            for arguments, error in [*invalid, (initial, "system_credentials_unsupported"),
                                     (update, "system_credentials_unsupported")]:
                with self.subTest(error=error, mode=arguments[0]):
                    output = self.provider_command(arguments, error=error)
                    output[:] = bytes(len(output))
                    self.assertFalse(credential.exists())
                    self.assertEqual(self.file_state(record), before)
                    self.assertEqual({path.name for path in directory.iterdir()}, {"record.enc"})
            # The independent, explicitly selected provider still authenticates
            # a fresh request; system failure never chooses that path itself.
            normal = directory / "normal-provider"
            normal.mkdir(mode=0o700)
            master, root = (bytearray([value] * 32) for value in (67, 97))
            seed = bytearray.fromhex(records.TEST_SEED)
            try:
                selected = self.seal_record(normal / "record.enc", deployment, "59" * 32,
                                            master, seed, root)
                response = self.fetch(selected, master, records._request(deployment, "59" * 32))
                try:
                    self.assertTrue(memoryview(response)[64:96] == memoryview(root),
                                    "normal_provider_root_changed")
                finally:
                    response[:] = bytes(len(response))
                self.assertEqual(self.file_state(record), before)
                self.assertFalse(credential.exists())
            finally:
                for secret in (master, seed, root):
                    secret[:] = bytes(len(secret))
