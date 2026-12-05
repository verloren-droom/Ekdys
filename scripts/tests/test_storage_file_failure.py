"""Real child-local file limits and strict product-fault receipt supervision."""
import os
from pathlib import Path
import resource
import signal
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from scripts.ekdys_tools import check_process, storage_file_failure
from scripts.tests.process_fixture import wait_dead


RECEIPT = b"storage_file_failure_observed write storage_commit_unknown"
PEER = r'''
import os, sys
frame = sys.stdin.buffer.read()
assert len(frame) == 96
mode = os.environ["EKDYS_FILE_FAILURE_TEST_MODE"]
if mode != "missing":
    print("storage_file_failure_observed write storage_commit_unknown", flush=True)
raise SystemExit(7 if mode == "nonzero" else 0)
'''

LIMIT_PEER = r'''
import errno, os, resource, signal, sys
path, limited = sys.argv[1], sys.argv[2] == "limited"
assert sys.stdin.buffer.read() == b""
assert resource.getrlimit(resource.RLIMIT_CORE) == (0, 0)
if limited:
    assert resource.getrlimit(resource.RLIMIT_FSIZE)[0] == 65536
    assert signal.getsignal(signal.SIGXFSZ) == signal.SIG_IGN
descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
try:
    try:
        written = os.pwrite(descriptor, b"x", 65536)
    except OSError as error:
        assert limited and error.errno == errno.EFBIG
        assert os.fstat(descriptor).st_size == 0
    else:
        assert not limited and written == 1
        assert os.fstat(descriptor).st_size == 65537
finally:
    os.close(descriptor)
print("storage_file_failure_limit_checked", flush=True)
'''


@unittest.skipUnless(os.name == "posix" and hasattr(resource, "RLIMIT_FSIZE")
                     and hasattr(signal, "SIGXFSZ"), "file-growth checks require POSIX limits")
class StorageFileFailureTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-file-failure-controller-")
        self.root = Path(self.directory.name)
        self.environment = os.environ.copy()
        self.processes = []
        self.original_limit = resource.getrlimit(resource.RLIMIT_FSIZE)
        self.original_core = resource.getrlimit(resource.RLIMIT_CORE)
        self.original_signal = signal.getsignal(signal.SIGXFSZ)
        self.frame = bytearray(96)
        popen = check_process.subprocess.Popen

        def spawn(*args, **kwargs):
            process = popen(*args, **kwargs)
            self.processes.append(process)
            return process

        self.spawn_patch = patch.object(check_process.subprocess, "Popen", side_effect=spawn)
        self.spawn_patch.start()

    def tearDown(self):
        self.spawn_patch.stop()
        self.frame[:] = bytes(len(self.frame))
        try:
            self.assertEqual(resource.getrlimit(resource.RLIMIT_FSIZE), self.original_limit)
            self.assertEqual(resource.getrlimit(resource.RLIMIT_CORE), self.original_core)
            self.assertEqual(signal.getsignal(signal.SIGXFSZ), self.original_signal)
            for process in self.processes:
                self.assertIsNotNone(process.returncode)
                for pipe in (process.stdin, process.stdout, process.stderr):
                    self.assertTrue(pipe.closed)
                wait_dead(process.pid)
        finally:
            self.directory.cleanup()

    def invoke_peer(self, mode):
        environment = {**self.environment, "EKDYS_FILE_FAILURE_TEST_MODE": mode}
        return storage_file_failure.invoke_child(
            storage_file_failure.child_command([sys.executable, "-I", "-c", PEER]),
            environment, memoryview(self.frame),
            time.monotonic() + 5, RECEIPT)

    def test_limit_returns_actual_efbig_only_in_disposable_child_and_normal_successor_can_grow(self):
        soft, hard = self.original_limit
        if hard != resource.RLIM_INFINITY and hard < storage_file_failure.FILE_LIMIT:
            self.skipTest("current hard file limit cannot host the fixed synthetic limit")
        if soft != resource.RLIM_INFINITY and soft <= storage_file_failure.FILE_LIMIT:
            self.skipTest("existing controller soft limit already prevents the normal successor growth")
        for limited in (True, False):
            path = self.root / ("limited.bin" if limited else "normal.bin")
            command = [sys.executable, "-I", "-c", LIMIT_PEER, str(path),
                       "limited" if limited else "normal"]
            receipt, observation = storage_file_failure.invoke_child(
                storage_file_failure.child_command(command, limited=limited),
                self.environment, b"", time.monotonic() + 5,
                b"storage_file_failure_limit_checked")
            self.assertEqual(receipt, b"storage_file_failure_limit_checked")
            self.assertEqual(observation["exit_code"], 0)
            self.assertEqual(path.stat().st_size, 0 if limited else storage_file_failure.FILE_LIMIT + 1)
            self.assertEqual(resource.getrlimit(resource.RLIMIT_FSIZE), self.original_limit)
            self.assertEqual(signal.getsignal(signal.SIGXFSZ), self.original_signal)
        self.assertEqual(len(self.processes), 2)
        self.assertIsNot(self.processes[0], self.processes[1])

    def test_missing_receipt_or_nonzero_exit_never_qualifies_and_next_owned_child_recovers(self):
        for mode, error in (("missing", "storage_file_failure_receipt"),
                            ("nonzero", "storage_file_failure_child_failed")):
            with self.subTest(mode=mode):
                with self.assertRaisesRegex(RuntimeError, "^" + error + "$"):
                    self.invoke_peer(mode)
                failed = self.processes[-1]
                self.assertIsNotNone(failed.returncode)
                self.assertTrue(all(pipe.closed for pipe in (failed.stdin, failed.stdout, failed.stderr)))
                wait_dead(failed.pid)
                receipt, observation = self.invoke_peer("normal")
                self.assertEqual(receipt, RECEIPT)
                self.assertEqual(observation["exit_code"], 0)
                self.assertIsNot(self.processes[-1], failed)


if __name__ == "__main__":
    unittest.main()
