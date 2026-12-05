"""Binary source failures and material ownership, without any Keychain access."""
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import signal
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts.checks import key_source as check_key_source
from scripts.tests.process_fixture import wait_dead


# These fixed bytes are synthetic pipe data, never a Keychain or database key.
MATERIAL = b"q" * 48
ACCOUNT = "0" * 32
PEER = r'''
import os
import sys
import time

data = sys.stdin.buffer.read(50)
mode = sys.argv[1]
scenario = os.environ.get("EKDYS_KEY_SOURCE_TEST_SCENARIO", "normal")
if scenario == "missing":
    os.write(2, b"keychain_missing\n")
    raise SystemExit(1)
if scenario == "unrelated_error":
    os.write(2, b"unrelated_failure\n")
    raise SystemExit(1)
if mode == "fetch":
    size = {"truncated": 47, "overflow": 49}.get(scenario, 48)
    os.write(1, b"q" * size)
    if scenario == "late_failure":
        raise SystemExit(7)
    if scenario == "exit_deadline":
        # Full material and both EOFs still do not establish successful exit.
        os.close(1)
        os.close(2)
        time.sleep(600)
else:
    if mode == "provision" and len(data) != 48:
        os.write(2, b"keychain_invalid_input\n")
        raise SystemExit(1)
    stage = "provisioned" if mode == "provision" else "removed"
    os.write(1, ('{"stage":"' + stage + '"}\n').encode())
'''


@unittest.skipUnless(os.name == "posix", "key source controller owns POSIX process groups")
class KeySourceControllerTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-key-source-test-")
        self.root = Path(self.directory.name)
        self.peer = self.root / "peer"
        self.peer.write_text(f"#!{sys.executable}\n" + PEER)
        self.peer.chmod(0o700)
        self.processes = []
        popen = check_key_source.subprocess.Popen

        def spawn(*args, **kwargs):
            process = popen(*args, **kwargs)
            self.processes.append(process)
            return process

        self.spawn_patch = patch.object(check_key_source.subprocess, "Popen", side_effect=spawn)
        self.spawn_patch.start()

    def tearDown(self):
        self.spawn_patch.stop()
        try:
            for process in self.processes:
                self.assertIsNotNone(process.returncode)
                for pipe in (process.stdin, process.stdout, process.stderr):
                    self.assertTrue(pipe.closed)
                wait_dead(process.pid)
        finally:
            self.directory.cleanup()

    def call(self, mode="fetch", scenario="normal", material=b"", timeout=5):
        environment = {**os.environ, "EKDYS_KEY_SOURCE_TEST_SCENARIO": scenario}
        return check_key_source.run_helper(
            self.peer, environment, mode, ACCOUNT, material, timeout=timeout)

    def recover(self):
        material, observation = self.call()
        try:
            self.assertEqual(material, MATERIAL)
            self.assertEqual(observation["stage"], "fetched")
            return observation["pid"]
        finally:
            material[:] = b"\0" * len(material)

    def test_normal_material_has_one_explicit_owner_and_new_process_can_recover(self):
        material, provisioned = self.call("provision", material=MATERIAL)
        self.assertIsNone(material)
        self.assertEqual(provisioned["stage"], "provisioned")
        received, fetched = self.call()
        try:
            self.assertEqual(received, MATERIAL)
            self.assertIsInstance(received, bytearray)
            self.assertNotEqual(provisioned["pid"], fetched["pid"])
            self.assertNotEqual(self.recover(), fetched["pid"])
        finally:
            received[:] = b"\0" * len(received)

    def test_bad_material_or_exit_cannot_qualify_and_new_owner_recovers(self):
        for scenario, error in (("truncated", "key_source_invalid_material"),
                                ("overflow", "key_source_output_limit"),
                                ("late_failure", "key_source_helper_failed"),
                                ("unrelated_error", "key_source_invalid_helper_error")):
            with self.subTest(scenario=scenario):
                with self.assertRaisesRegex(RuntimeError, error):
                    self.call(scenario=scenario)
                failed = self.processes[-1]
                self.assertNotEqual(self.recover(), failed.pid)

    def test_complete_material_and_eof_still_require_exit_before_deadline(self):
        with self.assertRaisesRegex(RuntimeError, "key_source_deadline"):
            self.call(scenario="exit_deadline", timeout=0.25)
        failed = self.processes[-1]
        self.assertEqual(failed.returncode, -signal.SIGKILL)
        self.assertNotEqual(self.recover(), failed.pid)

    def test_cleanup_failure_revokes_material_transfer_before_recovery(self):
        buffers = []
        original_bytearray = bytearray
        cleanup = check_key_source.cleanup_process_group

        def remember_buffer(*args, **kwargs):
            value = original_bytearray(*args, **kwargs)
            buffers.append(value)
            return value

        def cleanup_failure(process):
            cleanup(process)
            raise OSError("synthetic cleanup failure")

        with patch.object(check_key_source, "bytearray", remember_buffer, create=True), \
                patch.object(check_key_source, "cleanup_process_group", side_effect=cleanup_failure):
            with self.assertRaisesRegex(OSError, "synthetic cleanup failure"):
                self.call()
        self.assertTrue(any(len(value) == 48 for value in buffers))
        self.assertTrue(all(not any(value) for value in buffers),
                        "an unsuccessful return must retain no transferred plaintext buffer")
        self.recover()

    def test_expected_rejection_scrubs_unexpected_success_before_new_operation(self):
        buffers = []
        run_helper = check_key_source.run_helper

        def observe_return(*args, **kwargs):
            result = run_helper(*args, **kwargs)
            if result[0] is not None:
                buffers.append(result[0])
            return result

        with patch.object(check_key_source, "run_helper", side_effect=observe_return):
            with self.assertRaisesRegex(RuntimeError, "key_source_wrong_rejection"):
                check_key_source.expect_helper_rejection(
                    self.peer, os.environ, "fetch", ACCOUNT, "keychain_missing")
        self.assertEqual(len(buffers), 1)
        self.assertEqual(buffers[0], bytes(48))
        missing = check_key_source.expect_helper_rejection(
            self.peer, {**os.environ, "EKDYS_KEY_SOURCE_TEST_SCENARIO": "missing"},
            "fetch", ACCOUNT, "keychain_missing")
        self.assertEqual(missing["rejected"], "keychain_missing")
        self.recover()

    def test_unsafe_report_is_discarded_and_late_failure_never_keeps_passed(self):
        for encoding in ("raw", "hex"):
            with self.subTest(encoding=encoding):
                material = bytearray(MATERIAL)
                report = {"passed": True, "unexpected": material.decode() if encoding == "raw"
                          else material.hex()}
                with self.assertRaisesRegex(RuntimeError, "key_source_secret_in_report"):
                    check_key_source.finish_report(report, (material,))
                self.assertEqual(material, bytes(48))
                self.assertEqual(report, {"passed": False, "error": "key_source_secret_in_report"})

        def failed_after_result(_helper, _binary, _environment, report):
            report["passed"] = True
            raise RuntimeError("key_source_cleanup_failed")

        output = io.StringIO()
        with patch.object(sys, "argv", ["check_key_source.py", "--helper", str(self.peer),
                                        "--sqlcipher-prefix", str(self.root)]), \
                patch.object(check_key_source.sys, "platform", "darwin"), \
                patch.object(check_key_source.resource, "setrlimit"), \
                patch.object(check_key_source, "prepare_storage", return_value=(
                    self.root / "unused", {}, {"artifacts": {}})), \
                patch.object(check_key_source, "journey", side_effect=failed_after_result), \
                redirect_stdout(output):
            self.assertEqual(check_key_source.main(), 1)
        report = json.loads(output.getvalue())
        self.assertIs(report["passed"], False)
        self.assertIs(report["temporary_materials_removed"], False)
        self.assertEqual(report["error"], "key_source_cleanup_failed")


if __name__ == "__main__":
    unittest.main()
