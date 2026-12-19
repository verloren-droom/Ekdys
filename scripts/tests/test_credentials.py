"""Private verifier provisioning, failure preservation and fresh recovery."""
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import call, patch

from scripts.ekdys_tools import server_fixture
from scripts.ekdys_tools.plugin_archive import SOURCE_BYTES


# Fixed synthetic cross-language vectors; expected hashes are not calculated
# by the implementation under test or by a second copy of its hash expression.
TOKENS = ["0123456789abcdef" * 4, "fedcba9876543210" * 4]
HASHES = ["af48580eb49f3de8b99ef5fcca75dca55d676b71d05e3aa0244ecea90bd3bca2",
          "a5e6402257a2d3b964589a34e28c7a6871a47942736ec669ecb94943a7ba59f5"]
PROOF = {"publicKey": "a" * 64, "signature": "b" * 128}
CONTROL_PROOF = {"publicKey": "c" * 64, "signature": "d" * 128}
ADMINISTRATOR = {"id": "administrator:owner", "publicKey": CONTROL_PROOF["publicKey"]}


@unittest.skipUnless(os.name == "posix", "signer ownership requires POSIX process groups")
class CredentialSigningTests(unittest.TestCase):
    """Exercise bounded signer pipes and refusal/recovery without a Rust build."""

    def signer_fixture(self, directory, output, code=0, pause=False,
                       mode="--sign-bootstrap", request='{"subjects":[]}'):
        server = directory / "signer.py"
        server.write_text(
            f"#!{sys.executable}\n"
            "import sys, time\n"
            f"if sys.argv[1:] != [{mode!r}]:\n"
            "    sys.exit(2)\n"
            f"request = sys.stdin.buffer.read({32 + server_fixture.MAX_BOOTSTRAP_PAYLOAD_BYTES + 1})\n"
            f"if request != bytes([165]) * 32 + {request.encode('utf-8')!r}:\n"
            "    sys.exit(3)\n"
            f"sys.stdout.buffer.write({output!r})\n"
            "sys.stdout.buffer.flush()\n"
            + ("time.sleep(60)\n" if pause else f"sys.exit({code})\n")
        )
        server.chmod(0o700)
        return server

    def sign(self, server):
        with patch.object(server_fixture.secrets, "token_bytes", return_value=bytes([165]) * 32) as seed:
            result = server_fixture._sign_bootstrap_payload(server, '{"subjects":[]}')
        seed.assert_called_once_with(32)
        return result

    def test_private_pipe_signing_refuses_bad_metadata_or_exit_then_new_signer_recovers(self):
        valid = json.dumps(PROOF, separators=(",", ":")).encode() + b"\n"
        malformed = (
            (valid[:-1], 0), (valid + b"private extra line\n", 0),
            (b"private malformed json\n", 0), (b"\xff\n", 0),
            (json.dumps({**PROOF, "extra": True}).encode() + b"\n", 0),
            (json.dumps({**PROOF, "publicKey": "A" * 64}).encode() + b"\n", 0),
            (json.dumps({**PROOF, "signature": "b" * 126}).encode() + b"\n", 0),
            (b'{"publicKey":"' + b"a" * 64 + b'","signature":"' + b"b" * 128 + b'","signature":"x"}\n', 0),
            (valid, 7),
        )
        with tempfile.TemporaryDirectory(prefix="ekdys-signer-test-") as temporary:
            directory = Path(temporary)
            self.assertEqual(self.sign(self.signer_fixture(directory, valid)), PROOF)
            for output, code in malformed:
                with self.subTest(output_bytes=len(output), exit_code=code):
                    with self.assertRaisesRegex(RuntimeError, "^bootstrap_signing_failed$"):
                        self.sign(self.signer_fixture(directory, output, code))
                    self.assertEqual(self.sign(self.signer_fixture(directory, valid)), PROOF)
            self.assertEqual(list(directory.iterdir()), [directory / "signer.py"])

    def test_oversized_live_signer_is_reaped_and_pipes_close_before_recovery(self):
        valid = json.dumps(PROOF, separators=(",", ":")).encode() + b"\n"
        create = subprocess.Popen
        processes = []

        def capture(*args, **kwargs):
            process = create(*args, **kwargs)
            processes.append(process)
            self.assertEqual(args[0][1:], ["--sign-bootstrap"])
            return process

        with tempfile.TemporaryDirectory(prefix="ekdys-signer-owner-test-") as temporary:
            directory = Path(temporary)
            server = self.signer_fixture(directory, b"x" * 4096, pause=True)
            with patch.object(server_fixture.subprocess, "Popen", side_effect=capture):
                with self.assertRaisesRegex(RuntimeError, "^bootstrap_signing_failed$"):
                    self.sign(server)
            self.assertEqual(len(processes), 1)
            process = processes[0]
            self.assertIsNotNone(process.poll())
            self.assertTrue(process.stdin.closed)
            self.assertTrue(process.stdout.closed)
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            self.assertEqual(self.sign(self.signer_fixture(directory, valid)), PROOF)

    def test_control_signer_uses_separate_mode_and_bounds_then_new_valid_request_recovers(self):
        request = json.dumps({"administrator": "administrator:owner", "nonce": "f" * 64,
                              "configurationHash": "e" * 64}, separators=(",", ":"))
        valid = json.dumps(CONTROL_PROOF, separators=(",", ":")).encode() + b"\n"
        with tempfile.TemporaryDirectory(prefix="ekdys-control-signer-test-") as temporary:
            server = self.signer_fixture(Path(temporary), valid, mode="--sign-control", request=request)
            seed = bytes([165]) * 32
            self.assertEqual(server_fixture._sign_control_request(server, seed, request), CONTROL_PROOF)
            with patch.object(server_fixture.subprocess, "Popen") as launch:
                for invalid in ("", "x" * 513):
                    with self.assertRaisesRegex(RuntimeError, "^control_signing_failed$"):
                        server_fixture._sign_control_request(server, seed, invalid)
                launch.assert_not_called()
            self.assertEqual(server_fixture._sign_control_request(server, seed, request), CONTROL_PROOF)


class DeploymentAuthorizationProvisioningTests(unittest.TestCase):
    def test_exact_reviewed_artifacts_bind_scope_purpose_and_source_without_enrolling_changes(self):
        expected = [
            {"id": "dev.ekdys.chat",
             "packageHash": "e2b0358bd91eb704df50d61755b3b2d25bf43572af495c58c39ee8ec1f6e3481",
             "capabilities": ["host.app.handle"]},
            {"id": "dev.ekdys.autoreply",
             "packageHash": "2cdce65545934df959fb754c0798621a00d7a8154f5fd04b80bcb0ef6d294a13",
             "capabilities": ["host.event.subscribe", "host.event.read", "host.app.invoke"]},
        ]
        self.assertEqual(server_fixture.reference_authorization(), expected)
        self.assertEqual(server_fixture.startup_approval_count(expected), 4)
        self.assertEqual(server_fixture.startup_approval_count([]), 0)
        restricted = json.loads(json.dumps(expected))
        restricted[1]["capabilities"].remove("host.event.read")
        self.assertEqual(server_fixture.startup_approval_count(restricted), 3)
        restricted[0]["packageHash"] = "0" * 64
        self.assertEqual(server_fixture.startup_approval_count(restricted), 2)

        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-package-") as temporary:
            directory = Path(temporary)
            manifest = directory / "plugin.json"
            source = directory / "plugin.js"
            original_manifest = (server_fixture.REFERENCE_APPLICATION_PACKAGE / "plugin.json").read_bytes()
            original_source = (server_fixture.REFERENCE_APPLICATION_PACKAGE / "plugin.js").read_bytes()
            manifest.write_bytes(original_manifest)
            source.write_bytes(original_source)
            self.assertEqual(server_fixture._package_authorization(directory), expected[0])
            for field, value in (("scope", "other"), ("purpose", "Different disclosed use")):
                changed = json.loads(original_manifest)
                changed["permissions"][0][field] = value
                manifest.write_text(json.dumps(changed), encoding="utf-8")
                self.assertNotEqual(server_fixture._package_authorization(directory)["packageHash"], expected[0]["packageHash"])
            manifest.write_bytes(original_manifest + b" ")
            self.assertNotEqual(server_fixture._package_authorization(directory)["packageHash"], expected[0]["packageHash"])
            manifest.write_bytes(original_manifest)
            source.write_bytes(original_source + b"\n")
            self.assertNotEqual(server_fixture._package_authorization(directory)["packageHash"], expected[0]["packageHash"])
            source.write_bytes(b"x" * (SOURCE_BYTES + 1))
            with self.assertRaisesRegex(RuntimeError, "^authorization_package_invalid$"):
                server_fixture._package_authorization(directory)
            source.write_bytes(original_source)
            manifest.write_bytes(b'{"name":"dev.first","name":"dev.second"}')
            with self.assertRaisesRegex(RuntimeError, "^authorization_package_invalid$"):
                server_fixture._package_authorization(directory)
            manifest.write_bytes(original_manifest)
            self.assertEqual(server_fixture._package_authorization(directory), expected[0])


class CredentialProvisioningTests(unittest.TestCase):
    def setUp(self):
        signer = patch.object(server_fixture, "_sign_bootstrap_payload", return_value=PROOF)
        self.sign = signer.start()
        self.addCleanup(signer.stop)
        control = patch.object(server_fixture, "_sign_control_request", return_value=CONTROL_PROOF)
        control.start()
        self.addCleanup(control.stop)

    def assert_only_hash_file(self, directory, path):
        self.assertEqual(list(directory.iterdir()), [path])
        self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
        document = path.read_text()
        envelope = json.loads(document)
        self.assertEqual(set(envelope), {"payload", "signature"})
        self.assertEqual(envelope["signature"], PROOF["signature"])
        self.assertEqual(json.loads(envelope["payload"]), {"administrator": ADMINISTRATOR, "authorizationState": None, "authorization": server_fixture.reference_authorization(), "subjects": [
            {"id": f"subject:{index + 1}", "credentialHash": value}
            for index, value in enumerate(HASHES)
        ]})
        for token in TOKENS:
            self.assertNotIn(token, document)

    def provision(self, path):
        with patch.object(server_fixture.secrets, "token_hex", side_effect=TOKENS) as generate:
            result = server_fixture.create_credentials_file(path, path.parent / "server")
        self.assertEqual(generate.call_args_list, [call(32), call(32)])
        self.assertEqual(result[:2], (TOKENS, PROOF["publicKey"]))
        self.assertIsInstance(result[2], server_fixture._ControlCredentials)
        self.assertEqual(len(result[2].seed), 32)
        self.assertEqual(result[2].public_key, CONTROL_PROOF["publicKey"])
        self.assertEqual(result[2].startup_approvals, 4)
        payload = json.loads(path.read_text())["payload"]
        self.assertEqual(result[2].configuration_hash, hashlib.sha256(payload.encode("utf-8")).hexdigest())
        self.assertNotIn("seed=", repr(result[2]))
        self.assertEqual(self.sign.call_args, call(path.parent / "server", json.loads(path.read_text())["payload"]))

    def test_verifiers_are_private_from_first_write_and_replace_without_exposing_tokens(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-credential-test-") as temporary:
            directory = Path(temporary)
            path = directory / "credentials.json"
            path.write_text("previous configuration")
            path.chmod(0o644)
            original_dump = json.dump
            writes = []

            def inspect_first_write(document, output):
                mode = stat.S_IMODE(os.fstat(output.fileno()).st_mode)
                writes.append(mode)
                self.assertEqual(mode, 0o600)
                self.assertEqual(path.read_text(), "previous configuration")
                self.assertEqual(set(document), {"payload", "signature"})
                self.assertEqual(document["signature"], PROOF["signature"])
                self.assertEqual(json.loads(document["payload"]), {"administrator": ADMINISTRATOR, "authorizationState": None, "authorization": server_fixture.reference_authorization(), "subjects": [
                    {"id": f"subject:{index + 1}", "credentialHash": value}
                    for index, value in enumerate(HASHES)
                ]})
                return original_dump(document, output)

            with patch.object(server_fixture.json, "dump", side_effect=inspect_first_write):
                self.provision(path)
            self.assertEqual(writes, [0o600])
            self.assert_only_hash_file(directory, path)

    def test_write_or_replace_failure_prevents_launch_preserves_file_then_new_provisioning_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-credential-test-") as temporary:
            directory = Path(temporary)
            path = directory / "credentials.json"
            self.provision(path)
            original = path.read_bytes()

            def failed_write(_document, output):
                output.write('{"subjects":[')
                raise OSError("synthetic_write_failed")

            failures = (
                patch.object(server_fixture.json, "dump", side_effect=failed_write),
                patch.object(Path, "replace", side_effect=OSError("synthetic_replace_failed")),
            )
            for failure in failures:
                with failure, patch.object(server_fixture.secrets, "token_hex", side_effect=TOKENS), \
                        patch.object(server_fixture.subprocess, "Popen") as launch:
                    with self.assertRaisesRegex(OSError, "^synthetic_(write|replace)_failed$"):
                        server_fixture.ServerProcess(directory / "server", directory / "worker", directory)
                    launch.assert_not_called()
                self.assertEqual(path.read_bytes(), original)
                self.assert_only_hash_file(directory, path)
                self.provision(path)
                self.assert_only_hash_file(directory, path)

    def test_duplicate_random_tokens_fail_before_file_change_or_launch_then_recover(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-credential-test-") as temporary:
            directory = Path(temporary)
            path = directory / "credentials.json"
            self.provision(path)
            original = path.read_bytes()
            with patch.object(server_fixture.secrets, "token_hex", return_value=TOKENS[0]) as generate, \
                    patch.object(server_fixture.subprocess, "Popen") as launch:
                with self.assertRaisesRegex(RuntimeError, "^credential_generation_failed$"):
                    server_fixture.ServerProcess(directory / "server", directory / "worker", directory)
                self.assertEqual(generate.call_args_list, [call(32), call(32)])
                launch.assert_not_called()
            self.assertEqual(path.read_bytes(), original)
            self.assert_only_hash_file(directory, path)
            self.provision(path)
            self.assert_only_hash_file(directory, path)

    def test_signing_failure_preserves_previous_file_and_prevents_launch_then_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-credential-signing-test-") as temporary:
            directory = Path(temporary)
            path = directory / "credentials.json"
            self.provision(path)
            original = path.read_bytes()
            with patch.object(server_fixture, "_sign_bootstrap_payload", side_effect=RuntimeError("bootstrap_signing_failed")), \
                    patch.object(server_fixture.subprocess, "Popen") as launch:
                with self.assertRaisesRegex(RuntimeError, "^bootstrap_signing_failed$"):
                    server_fixture.ServerProcess(directory / "server", directory / "worker", directory)
                launch.assert_not_called()
            self.assertEqual(path.read_bytes(), original)
            self.assert_only_hash_file(directory, path)
            self.provision(path)
            self.assert_only_hash_file(directory, path)

    def test_shared_signing_root_and_administrator_key_refuse_before_replace_then_recover(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-control-key-test-") as temporary:
            directory = Path(temporary)
            path = directory / "credentials.json"
            self.provision(path)
            original = path.read_bytes()
            with patch.object(server_fixture, "_sign_control_request", return_value=PROOF), \
                    patch.object(server_fixture.subprocess, "Popen") as launch:
                with self.assertRaisesRegex(RuntimeError, "^credential_generation_failed$"):
                    server_fixture.ServerProcess(directory / "server", directory / "worker", directory)
                launch.assert_not_called()
            self.assertEqual(path.read_bytes(), original)
            self.assert_only_hash_file(directory, path)
            self.provision(path)
            self.assert_only_hash_file(directory, path)

    def test_replaced_file_cannot_choose_the_pin_passed_to_the_child(self):
        provision = server_fixture.create_credentials_file
        expected = []

        def replace_after_provision(path, server):
            result = provision(path, server)
            expected.append(result[2].configuration_hash)
            # A file replacement after provisioning must not become the trust
            # input for the child about to read that same path.
            path.write_bytes(b'{"payload":"replaced","signature":"' + b"b" * 128 + b'"}')
            return result

        with tempfile.TemporaryDirectory(prefix="ekdys-configuration-pin-test-") as temporary:
            directory = Path(temporary)
            with patch.object(server_fixture, "create_credentials_file", side_effect=replace_after_provision), \
                    patch.object(server_fixture, "initialize_credentials_checkpoint") as initialize, \
                    patch.object(server_fixture.subprocess, "Popen", side_effect=RuntimeError("synthetic_launch_boundary")) as launch:
                with self.assertRaisesRegex(RuntimeError, "^synthetic_launch_boundary$"):
                    server_fixture.ServerProcess(directory / "server", directory / "worker", directory)
            self.assertEqual(len(expected), 1)
            self.assertEqual(initialize.call_args.args[-1], expected[0])
            self.assertEqual(launch.call_args.args[0][1], "--serve")
            self.assertEqual(launch.call_args.args[0][5], str(directory / "checkpoint/current.json"))
            self.assertEqual(launch.call_args.args[0][7], expected[0])
            self.assertNotEqual(expected[0], hashlib.sha256(b"replaced").hexdigest())

    def test_fresh_provisioning_refuses_existing_checkpoint_before_replacing_credentials(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-existing-checkpoint-test-") as temporary:
            directory = Path(temporary)
            credentials = directory / "credentials.json"
            credentials.write_bytes(b"previous signed verifier envelope")
            parent = directory / "checkpoint"
            parent.mkdir(mode=0o700)
            checkpoint = parent / "current.json"
            checkpoint.write_bytes(b"previous checkpoint")
            before = (credentials.read_bytes(), checkpoint.read_bytes())
            with patch.object(server_fixture, "create_credentials_file") as provision, \
                    patch.object(server_fixture.subprocess, "Popen") as launch:
                with self.assertRaisesRegex(RuntimeError, "^credential_checkpoint_already_initialized$"):
                    server_fixture.ServerProcess(directory / "server", directory / "worker", directory)
                provision.assert_not_called()
                launch.assert_not_called()
            self.assertEqual((credentials.read_bytes(), checkpoint.read_bytes()), before)

    def test_retained_material_launch_failure_preserves_both_files_without_reprovisioning(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-retained-credentials-test-") as temporary:
            directory = Path(temporary)
            credentials = directory / "credentials.json"
            with patch.object(server_fixture.secrets, "token_hex", side_effect=TOKENS):
                material = server_fixture.create_credentials_file(credentials, directory / "server")
            checkpoint = directory / "checkpoint/current.json"
            checkpoint.parent.mkdir(mode=0o700)
            checkpoint.write_text(json.dumps({"phase": "ready", "root": material[1],
                                              "hash": material[2].configuration_hash}), encoding="utf-8")
            checkpoint.chmod(0o600)

            def policy_state():
                state = []
                for path in (credentials, checkpoint):
                    metadata = path.stat()
                    state.append((path.read_bytes(), metadata.st_ino, metadata.st_mtime_ns, metadata.st_mode))
                return state

            before = policy_state()
            self.sign.reset_mock()
            # No provisioning mock supplies the reused identity: this real
            # retained tuple must reach the normal launch without any writes.
            with patch.object(server_fixture.subprocess, "Popen", side_effect=RuntimeError("synthetic_launch_boundary")) as launch:
                with self.assertRaisesRegex(RuntimeError, "^synthetic_launch_boundary$"):
                    server_fixture.ServerProcess(directory / "server", directory / "worker", directory,
                                              bootstrap_credentials=material)
            self.assertEqual(launch.call_count, 1)
            self.assertEqual(launch.call_args.args[0][1], "--serve")
            self.assertEqual(launch.call_args.args[0][5:8],
                             [str(checkpoint), material[1], material[2].configuration_hash])
            self.sign.assert_not_called()
            self.assertEqual(policy_state(), before)


@unittest.skipUnless(os.name == "posix", "checkpoint helper ownership requires POSIX process groups")
class CredentialCheckpointHelperTests(unittest.TestCase):
    """Verify CLI acknowledgement, independent pins and bounded child ownership."""

    configuration_hash = "e" * 64

    def initializer_fixture(self, directory, output, *, code=0, pause=False):
        server = directory / "initializer.py"
        credentials = directory / "credentials.json"
        checkpoint = directory / "checkpoint/current.json"
        server.write_text(
            f"#!{sys.executable}\n"
            "import sys, time\n"
            f"if sys.argv[1:] != {['--initialize-credentials', str(credentials), str(checkpoint), PROOF['publicKey'], self.configuration_hash]!r}:\n"
            "    sys.exit(2)\n"
            f"sys.stdout.buffer.write({output!r})\n"
            "sys.stdout.buffer.flush()\n"
            + ("time.sleep(60)\n" if pause else f"sys.exit({code})\n")
        )
        server.chmod(0o700)
        return server, credentials, checkpoint

    def initialize(self, server, credentials, checkpoint):
        server_fixture.initialize_credentials_checkpoint(server, credentials, checkpoint,
                                                        PROOF["publicKey"], self.configuration_hash)

    def test_only_complete_acknowledgement_and_successful_exit_confirm_initialization(self):
        valid = ("configuration_initialized " + self.configuration_hash + "\n").encode("ascii")
        wrong_hash = ("configuration_initialized " + "f" * 64 + "\n").encode("ascii")
        malformed = ((valid[:-1], 0), (valid + b"unexpected private fragment\n", 0),
                     (wrong_hash, 0), (valid, 7))
        with tempfile.TemporaryDirectory(prefix="ekdys-checkpoint-helper-test-") as temporary:
            directory = Path(temporary)
            for output, code in malformed:
                with self.subTest(output_bytes=len(output), exit_code=code):
                    paths = self.initializer_fixture(directory, output, code=code)
                    paths[1].write_bytes(b"replaced untrusted verifier file")
                    with self.assertRaisesRegex(RuntimeError, "^credential_checkpoint_initialization_failed$"):
                        self.initialize(*paths)
                    self.initialize(*self.initializer_fixture(directory, valid))
                    self.assertEqual(paths[1].read_bytes(), b"replaced untrusted verifier file")
                    self.assertEqual(stat.S_IMODE(paths[2].parent.stat().st_mode), 0o700)

    def test_oversized_live_initializer_is_reaped_and_output_pipe_closed_before_recovery(self):
        create = subprocess.Popen
        processes = []

        def capture(*arguments, **options):
            self.assertEqual(options["stdin"], subprocess.DEVNULL)
            process = create(*arguments, **options)
            processes.append(process)
            return process

        with tempfile.TemporaryDirectory(prefix="ekdys-checkpoint-helper-owner-") as temporary:
            directory = Path(temporary)
            paths = self.initializer_fixture(directory, b"x" * 4096, pause=True)
            with patch.object(server_fixture.subprocess, "Popen", side_effect=capture):
                with self.assertRaisesRegex(RuntimeError, "^credential_checkpoint_initialization_failed$"):
                    self.initialize(*paths)
            self.assertEqual(len(processes), 1)
            process = processes[0]
            self.assertIsNotNone(process.poll())
            self.assertTrue(process.stdout.closed)
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            valid = ("configuration_initialized " + self.configuration_hash + "\n").encode("ascii")
            self.initialize(*self.initializer_fixture(directory, valid))


if __name__ == "__main__":
    unittest.main()
