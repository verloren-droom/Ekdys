"""Storage build preparation rejects stale artifacts after real Cargo-process faults."""
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from scripts.checks import sqlcipher as check_storage
from scripts.ekdys_tools import sqlcipher
from scripts.tests.process_fixture import wait_dead


OLD_BINARY = b"synthetic stale artifact from another same-named package\n"
NEW_BINARY = b"synthetic artifact rebuilt from the current tool\n"
CLEAN_STDOUT = b"cleaned current tool only\n"
CLEAN_STDERR = b"retained dependency artifacts\n"
BUILD_STDOUT = b"built current tool\n"
BUILD_STDERR = b"finished synthetic build\n"

FAKE_CARGO = r'''
import json
import os
from pathlib import Path
import sys
import time

arguments = sys.argv[1:]
action = arguments[0]
target = Path(arguments[arguments.index("--target-dir") + 1])
binary = target / "debug/ekdys-storage-check"
with Path(os.environ["EKDYS_STORAGE_BUILD_TEST_LOG"]).open("a") as log:
    log.write(json.dumps({"action": action, "arguments": arguments, "pid": os.getpid()}) + "\n")
mode = os.environ["EKDYS_STORAGE_BUILD_TEST_MODE"]
if action == "clean":
    if mode == "nonzero":
        sys.stderr.write("synthetic package clean failed\n")
        raise SystemExit(7)
    if mode == "deadline":
        time.sleep(600)
        raise SystemExit(9)
    if mode == "overflow":
        sys.stderr.buffer.write(b"x" * 131073)
        sys.stderr.buffer.flush()
        time.sleep(600)
        raise SystemExit(9)
    binary.unlink()
    sys.stdout.buffer.write(b"cleaned current tool only\n")
    sys.stderr.buffer.write(b"retained dependency artifacts\n")
elif action == "build":
    # A successful result cannot be manufactured while the stale artifact remains.
    if binary.exists():
        raise SystemExit(8)
    binary.write_bytes(b"synthetic artifact rebuilt from the current tool\n")
    sys.stdout.buffer.write(b"built current tool\n")
    sys.stderr.buffer.write(b"finished synthetic build\n")
else:
    raise SystemExit(10)
'''


def sha256(value):
    return hashlib.sha256(value).hexdigest()


@unittest.skipUnless(os.name == "posix", "storage builds own POSIX child process groups")
class StorageBuildTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-storage-build-test-")
        self.root = Path(self.directory.name).resolve()
        self.addCleanup(self.directory.cleanup)
        self.prefix = self.root / "native"
        self.native = self.prefix / "lib/libsqlcipher.a"
        self.header = self.prefix / "include/sqlcipher/sqlite3.h"
        self.binary = self.root / "target/storage-check/debug/ekdys-storage-check"
        files = {
            self.native: b"synthetic native archive\n",
            self.header: b"synthetic native header\n",
            self.binary: OLD_BINARY,
            self.root / "tools/storage-check/Cargo.toml": b"synthetic tool manifest\n",
            self.root / "tools/storage-check/Cargo.lock": b"synthetic tool lock\n",
            self.root / "tools/storage-check/src/main.rs": b"// synthetic current tool\n",
            self.root / "crates/ekdys-core/Cargo.toml": b"synthetic core manifest\n",
            self.root / "crates/ekdys-core/src/lib.rs": b"// synthetic core\n",
        }
        for path, value in files.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(value)
        self.cargo = self.root / "cargo"
        self.cargo.write_text(f"#!{sys.executable}\n" + FAKE_CARGO)
        self.cargo.chmod(0o700)
        self.log = self.root / "cargo-calls.jsonl"
        self.mode = "normal"
        self.children = []
        self.child_type = check_storage.CheckProcess
        self.patch_root = patch.object(check_storage, "ROOT", self.root)
        self.patch_environment = patch.object(sqlcipher, "rust_environment", side_effect=self.environment)
        self.patch_root.start()
        self.patch_environment.start()
        self.addCleanup(self.patch_root.stop)
        self.addCleanup(self.patch_environment.stop)

    def environment(self, inherited):
        return {**inherited, "CARGO": str(self.cargo), "RUSTUP_TOOLCHAIN": "synthetic-test",
                "EKDYS_STORAGE_BUILD_TEST_LOG": str(self.log),
                "EKDYS_STORAGE_BUILD_TEST_MODE": self.mode}

    def child(self, command, environment, *, timeout, budget, stages):
        # Only the faulting clean child's test deadline is shortened. Its real
        # pipe budget, process-group ownership, finish and close remain intact.
        if self.mode == "deadline" and command[1] == "clean":
            timeout = min(timeout, 1)
        self.assertFalse(stages)
        child = self.child_type(command, environment, timeout=timeout, budget=budget, stages=stages)
        self.children.append(child)
        return child

    def calls(self):
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def assert_released(self, children):
        for child in children:
            self.assertIsNotNone(child.process.returncode)
            for pipe in (child.process.stdin, child.process.stdout, child.process.stderr):
                self.assertTrue(pipe.closed)
            wait_dead(child.process.pid)

    def assert_recovered(self, child_start, call_start):
        binary, environment, report = check_storage.prepare_storage(self.prefix)
        self.assertEqual(binary, self.binary)
        self.assertEqual(binary.read_bytes(), NEW_BINARY)
        self.assertTrue(report["passed"])
        self.assertEqual(environment["SQLCIPHER_LIB_DIR"], str(self.native.parent))
        self.assertEqual(report["artifacts"]["tool"], sha256(NEW_BINARY))
        self.assertNotEqual(report["artifacts"]["tool"], sha256(OLD_BINARY))
        self.assertEqual(report["artifacts"]["native_library"], sha256(self.native.read_bytes()))
        self.assertEqual(report["artifacts"]["native_header"], sha256(self.header.read_bytes()))
        self.assertEqual(report["clean_output_sha256"],
                         {"stdout": sha256(CLEAN_STDOUT), "stderr": sha256(CLEAN_STDERR)})
        self.assertEqual(report["build_output_sha256"],
                         {"stdout": sha256(BUILD_STDOUT), "stderr": sha256(BUILD_STDERR)})
        recovered_calls = self.calls()[call_start:]
        self.assertEqual([call["action"] for call in recovered_calls], ["clean", "build"])
        for call in recovered_calls:
            arguments = call["arguments"]
            manifest = arguments[arguments.index("--manifest-path") + 1]
            target = arguments[arguments.index("--target-dir") + 1]
            self.assertEqual(manifest, str(self.root / "tools/storage-check/Cargo.toml"))
            self.assertEqual(target, str(self.root / "target/storage-check"))
            self.assertIn("--locked", arguments)
            self.assertIn("--offline", arguments)
        clean_arguments = recovered_calls[0]["arguments"]
        self.assertEqual(clean_arguments[clean_arguments.index("-p") + 1], "ekdys-storage-check")
        self.assertEqual(clean_arguments[clean_arguments.index("--profile") + 1], "dev")
        self.assert_released(self.children[child_start:])

    def test_failed_clean_never_builds_or_qualifies_stale_artifact_and_next_prepare_recovers(self):
        for mode, error in (("nonzero", "storage_check_clean_failed"),
                            ("deadline", "storage_check_child_deadline"),
                            ("overflow", "storage_check_output_limit")):
            with self.subTest(mode=mode):
                self.binary.write_bytes(OLD_BINARY)
                self.mode = mode
                child_start, call_start = len(self.children), len(self.calls())
                with patch.object(check_storage, "CheckProcess", side_effect=self.child):
                    with self.assertRaisesRegex(RuntimeError, error):
                        check_storage.prepare_storage(self.prefix)
                    self.assertEqual(self.binary.read_bytes(), OLD_BINARY)
                    fault_calls = self.calls()[call_start:]
                    self.assertEqual([call["action"] for call in fault_calls], ["clean"])
                    self.assertEqual(len(self.children) - child_start, 1)
                    self.assert_released(self.children[child_start:])
                    self.mode = "normal"
                    self.assert_recovered(len(self.children), len(self.calls()))

    def test_clean_and_build_share_the_original_deadline_and_reject_late_success(self):
        cases = (
            ((100, 107, 155, 170), (173, 125), False),
            ((100, 110, 280), (170,), True),
            ((100, 107, 155, 280), (173, 125), True),
        )
        for clock_values, expected_timeouts, expired in cases:
            with self.subTest(clock=clock_values):
                starts = []
                finished = []

                class FinishedChild:
                    output = {"stdout": b"synthetic stage\n", "stderr": b""}

                    def __init__(self, command, _environment, *, timeout, budget, stages):
                        if stages:
                            raise AssertionError("Cargo output is not a storage stage protocol")
                        self.action = command[1]
                        starts.append((command[1], timeout, budget))

                    def __enter__(self):
                        return self

                    def __exit__(self, *_error):
                        return None

                    def finish(self):
                        finished.append(self.action)
                        return 0

                ticks = iter(clock_values)
                clock = SimpleNamespace(monotonic=lambda: next(ticks))
                with patch.object(check_storage, "time", clock), \
                        patch.object(check_storage, "CheckProcess", FinishedChild):
                    if expired:
                        with self.assertRaisesRegex(RuntimeError, "storage_check_build_deadline"):
                            check_storage.prepare_storage(self.prefix)
                    else:
                        _, _, report = check_storage.prepare_storage(self.prefix)
                        self.assertTrue(report["passed"])
                self.assertEqual(tuple(start[1] for start in starts), expected_timeouts)
                self.assertEqual([start[0] for start in starts],
                                 ["clean"] if len(expected_timeouts) == 1 else ["clean", "build"])
                self.assertEqual(finished, [start[0] for start in starts])
                self.assertTrue(all(start[2] == 131072 for start in starts))
