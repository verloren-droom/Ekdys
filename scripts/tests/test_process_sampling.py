import ctypes
import errno
import os
import select
import subprocess
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from scripts.benchmarks import execution as bench_m1
from scripts.ekdys_tools import process_sampling as sampling
from scripts.ekdys_tools.processes import cleanup_process_group


def snapshot(pid, parent, rss=4096, seconds=1):
    return sampling._Snapshot(pid, parent, seconds, 0, rss)


class NativeFixture:
    def __init__(self, records, children):
        self.records = records
        self.listings = children
        self.queries = {}

    def snapshot(self, pid):
        self.queries[pid] = self.queries.get(pid, 0) + 1
        value = self.records.get(pid)
        if callable(value):
            value = value(self.queries[pid])
        if isinstance(value, Exception):
            raise value
        return value

    def children(self, pid):
        value = self.listings.get(pid, [])
        if isinstance(value, Exception):
            raise value
        return value


class ProcessSamplingTests(unittest.TestCase):
    def test_benchmark_sampling_failure_or_missing_samples_fails_then_valid_run_recovers(self):
        def invoke(_args, operation, **_options):
            states = iter((None, 0))
            child = SimpleNamespace(pid=123, poll=lambda: next(states))
            return operation(child), 0, False

        for sample, expected in (
            (PermissionError(errno.EPERM, "denied"), "benchmark resource sampling failed"),
            ({"parent_rss_kib": 0}, "benchmark collected no valid resource samples"),
            ({"parent_rss_kib": 2, "tree_rss_kib": 3, "processes": 2}, None),
        ):
            with self.subTest(sample=sample):
                def observe(*_args):
                    if isinstance(sample, Exception):
                        raise sample
                    return sample

                with patch.object(bench_m1, "run_process_group", side_effect=invoke), \
                        patch.object(bench_m1, "sample_tree", side_effect=observe), \
                        patch.object(bench_m1.time, "sleep"):
                    result = bench_m1.benchmark(__file__, "smoke", {})
                self.assertEqual(result["failure"], expected)

    def test_tree_rss_includes_nested_children_and_disappearing_child_does_not_poison_recovery(self):
        native = NativeFixture(
            {1: snapshot(1, 999, 8192), 2: snapshot(2, 1, 16_384),
             3: lambda count: snapshot(3, 1) if count == 1 else None,
             4: snapshot(4, 2, 32_768)},
            {1: [2, 3], 2: [4], 3: []},
        )
        self.assertEqual(sampling._tree(native, 1), (8, 56, 3))
        native.records[3] = snapshot(3, 1, 2048, seconds=2)
        self.assertEqual(sampling._tree(native, 1), (8, 58, 4))
        native.records[1] = None
        self.assertEqual(sampling._tree(native, 1), (0, 0, 0))

    def test_reused_pid_changed_parent_unknown_permissions_and_tree_overflow_fail_explicitly(self):
        for records, listings, limit in (
            ({1: snapshot(1, 999), 2: lambda count: snapshot(2, 1, seconds=count)}, {1: [2]}, 1024),
            ({1: snapshot(1, 999), 2: snapshot(2, 50)}, {1: [2]}, 1024),
            ({1: snapshot(1, 999), 2: PermissionError(errno.EPERM, "denied")}, {1: [2]}, 1024),
            ({1: snapshot(1, 999)}, {1: [1]}, 1024),
            ({1: snapshot(1, 999), 2: snapshot(2, 1)}, {1: [2]}, 1),
            ({1: snapshot(1, 999)}, {1: ProcessLookupError(errno.ESRCH, "not gone")}, 1024),
        ):
            with self.subTest(records=records, listings=listings, limit=limit):
                with patch.object(sampling, "MAX_PROCESSES", limit):
                    with self.assertRaises((OSError, ValueError)):
                        sampling._tree(NativeFixture(records, listings), 1)
        self.assertEqual(sampling._tree(NativeFixture({1: snapshot(1, 999)}, {}), 1), (4, 4, 1))

    def test_native_count_units_capacity_short_queries_and_unknown_errors_are_not_zero(self):
        class Library:
            result = 1
            error = 0

            def proc_listchildpids(self, pid, buffer, size):
                ctypes.set_errno(self.error)
                buffer[0] = 20
                return self.result

            def proc_pidinfo(self, *args):
                ctypes.set_errno(self.error)
                return self.result

        native = sampling._Native.__new__(sampling._Native)
        native.library = Library()
        self.assertEqual(native.children(10), [20])
        for returned, code in ((sampling.MAX_CHILDREN, 0), (-1, errno.EPERM), (0, errno.EPERM)):
            native.library.result, native.library.error = returned, code
            with self.assertRaises((OSError, ValueError)):
                native.children(10)
        for returned, code in ((1, 0), (0, 0), (0, errno.EPERM)):
            native.library.result, native.library.error = returned, code
            with self.assertRaises(OSError):
                native.snapshot(10)
        native.library.result, native.library.error = 0, errno.ESRCH
        self.assertIsNone(native.snapshot(10))

    def test_benchmark_retains_schema_start_time_and_non_mac_ps_path(self):
        with patch.object(bench_m1.sys, "platform", "darwin"), \
                patch.object(bench_m1, "sample_rss", return_value=(10, 25, 3)), \
                patch.object(bench_m1.time, "monotonic", side_effect=(100, 100.125)), \
                patch.object(bench_m1, "run_command", side_effect=AssertionError("must not exec ps")):
            self.assertEqual(bench_m1.sample_tree(123, 1.23456), {
                "elapsed_seconds": 1.235, "parent_rss_kib": 10, "tree_rss_kib": 25,
                "processes": 3, "sampler_seconds": 0.125,
                "sampler_backend": "macos_libproc_taskallinfo",
            })
        with patch.object(bench_m1.sys, "platform", "linux"), \
                patch.object(bench_m1, "run_command", return_value="1 99 10\n2 1 20\n3 2 30\n4 99 40\n") as command:
            observed = bench_m1.sample_tree(1, 7)
            self.assertEqual((observed["parent_rss_kib"], observed["tree_rss_kib"], observed["processes"]), (10, 60, 3))
            self.assertEqual(command.call_args.args[0], ["ps", "-axo", "pid=,ppid=,rss="])

    @unittest.skipUnless(sys.platform == "darwin", "actual Apple libproc ABI journey")
    def test_actual_native_library_observes_child_and_grandchild_then_fresh_operation(self):
        # Parent and grandchild wait on inherited pipe EOF, so all descendants
        # leave if this test owner fails. Successful cleanup still waits/reaps.
        code = """
import os, subprocess, sys
child = subprocess.Popen([sys.executable, '-c', 'import sys; sys.stdin.buffer.read()'],
                         stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
print(child.pid, flush=True)
try:
    sys.stdin.buffer.read()
finally:
    child.stdin.close()
    child.wait(timeout=5)
"""
        parent = subprocess.Popen([sys.executable, "-c", code], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                  start_new_session=True)
        try:
            self.assertTrue(select.select([parent.stdout], [], [], 5)[0], "fixture did not become ready")
            grandchild = int(parent.stdout.readline(64))
            native = sampling._Native()
            self.assertEqual(native.library.proc_pidinfo.restype, ctypes.c_int)
            self.assertEqual(native.library.proc_listchildpids.restype, ctypes.c_int)
            self.assertIn(grandchild, native.children(parent.pid))
            rss, tree, count = sampling._tree(native, parent.pid)
            self.assertEqual(count, 2)
            self.assertGreater(rss, 0)
            self.assertGreater(tree, rss)
            parent.stdin.close()
            parent.wait(timeout=5)
            self.assertEqual(parent.returncode, 0)
            self.assertEqual(sampling._tree(native, parent.pid), (0, 0, 0))
            self.assertGreater(sampling._tree(native, os.getpid())[0], 0)
        finally:
            if not parent.stdin.closed:
                parent.stdin.close()
            try:
                parent.wait(timeout=5)
            finally:
                try:
                    cleanup_process_group(parent)
                finally:
                    parent.stdout.close()
                    parent.stderr.close()


if __name__ == "__main__":
    unittest.main()
