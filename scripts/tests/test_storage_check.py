"""Real pipe failures and cleanup for the synthetic storage controller, without SQLite."""
import os
from pathlib import Path
import signal
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from scripts.checks import sqlcipher as check_storage
from scripts.ekdys_tools import check_process
from scripts.tests.process_fixture import EXITING_FIXTURE, read_pid, wait_dead, wait_for


PEER = r'''
import json
import os
from pathlib import Path
import sys
import time

def reject(code):
    print(code, file=sys.stderr)
    raise SystemExit(1)

key = sys.stdin.buffer.read(32)
if len(key) != 32:
    reject("storage_key_input")
store_id = sys.stdin.buffer.read(16)
if len(store_id) != 16:
    reject("storage_context_input")
if store_id != bytes(range(16)):
    reject("storage_context_failed")
identity = {"cipher_version":"synthetic", "sqlite_version":"synthetic", "provider":"synthetic"}
mode = sys.argv[-1]
if sys.argv[1] == "open":
    if sys.stdin.buffer.read() != b"":
        raise SystemExit(9)
    if mode == "known_rejection":
        print("storage_integrity_failed", file=sys.stderr)
        raise SystemExit(1)
    if mode == "wrong_rejection":
        print("unrelated_failure", file=sys.stderr)
        raise SystemExit(1)
    print(json.dumps({"stage":"verified", **identity}), flush=True)
    if mode == "nonzero":
        raise SystemExit(7)
    if mode == "extra_stage":
        print(json.dumps({"stage":"verified", **identity}), flush=True)
else:
    ready = (json.dumps({"stage":"wal_ready", **identity}) + "\n").encode()
    if mode == "crash_closed":
        ready += b'{"stage":"closed"}\n'
    if mode == "crash_incomplete":
        ready += b"truncated"
    if mode == "crash_stderr":
        os.write(2, b"storage_write_failed\n")
    # Keep the ready stage and any forbidden suffix in one atomic pipe write.
    os.write(1, ready)
    if mode in ("exited_zero", "exited_error"):
        raise SystemExit(0 if mode == "exited_zero" else 7)
    if mode == "crash_overflow":
        if sys.stdin.buffer.read(1) != b"f":
            raise SystemExit(9)
        os.write(2, b"x" * 257)
        written = Path(os.environ["EKDYS_STORAGE_TEST_WRITTEN"])
        temporary = written.with_suffix(".tmp")
        temporary.write_text(str(os.getpid()))
        temporary.replace(written)
    if sys.stdin.buffer.read() != b"c":
        raise SystemExit(9)
    print('{"stage":"closed"}', flush=True)
    if mode == "late_overflow":
        sys.stderr.write("x" * 10000)
        sys.stderr.flush()
    if mode == "incomplete":
        sys.stdout.write("truncated")
        sys.stdout.flush()
    if mode == "deadline":
        time.sleep(600)
'''


@unittest.skipUnless(os.name == "posix", "storage controller owns POSIX process groups")
class StorageControllerTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-storage-controller-test-")
        self.root = Path(self.directory.name)
        self.peer = self.root / "peer"
        self.peer.write_text(f"#!{sys.executable}\n" + PEER)
        self.peer.chmod(0o700)
        self.environment = os.environ.copy()
        self.key = bytearray(32)
        self.store_id = bytearray(range(16))

    def tearDown(self):
        self.key[:] = b"\0" * len(self.key)
        self.store_id[:] = b"\0" * len(self.store_id)
        self.directory.cleanup()

    def assert_released(self, child):
        self.assertIsNotNone(child.process.returncode)
        for pipe in (child.process.stdin, child.process.stdout, child.process.stderr):
            self.assertTrue(pipe.closed)
        wait_dead(child.process.pid)

    def recover(self):
        with check_process.CheckProcess([str(self.peer), "create", "recovered"], self.environment) as child:
            child.send(memoryview(self.key))
            child.send(memoryview(self.store_id))
            self.assertEqual(check_storage.stage(child.line(), "wal_ready")["provider"], "synthetic")
            child.send(b"c", eof=True)
            self.assertEqual(check_storage.stage(child.line(), "closed"), {"stage": "closed"})
            self.assertEqual(child.finish(), 0)
            self.assertFalse(child.lines)
            self.assertFalse(child.output["stderr"])
        self.assert_released(child)
        return child

    def test_build_capture_retains_long_receipt_and_unterminated_diagnostic_without_stages(self):
        receipt = b'{"reason":"compiler-artifact","path":"' + b"x" * 6000 + b'"}\n'
        for suffix in (b"", b"final diagnostic without newline"):
            with self.subTest(unterminated=bool(suffix)):
                output = receipt + suffix
                command = [sys.executable, "-c", "import os; os.write(1, " + repr(output) + ")"]
                with check_process.CheckProcess(command, self.environment, budget=131072, stages=False) as child:
                    self.assertEqual(child.finish(), 0)
                    self.assertEqual(bytes(child.output["stdout"]), output)
                    self.assertFalse(child.output["stderr"])
                    self.assertFalse(child.pending)
                    self.assertFalse(child.lines)
                    with self.assertRaisesRegex(RuntimeError, "storage_check_stages_disabled"):
                        child.line()
                self.assert_released(child)

        # The exact same long line must still fail on a storage protocol pipe.
        command = [sys.executable, "-c", "import os; os.write(1, " + repr(receipt) + ")"]
        with self.assertRaisesRegex(RuntimeError, "storage_check_line_limit"):
            with check_process.CheckProcess(command, self.environment, budget=131072) as child:
                child.finish()
        self.assert_released(child)
        self.recover()

    def test_build_capture_keeps_output_deadline_exit_and_cleanup_checks_then_recovers(self):
        for name, script, error in (
            ("overflow", "import os; os.write(1, b'x' * 131073)", "storage_check_output_limit"),
            ("deadline", "import time; time.sleep(600)", "storage_check_child_deadline"),
            ("nonzero", "import sys; print('failed'); sys.exit(7)", None),
        ):
            with self.subTest(name=name):
                command = [sys.executable, "-c", script]
                if error:
                    with self.assertRaisesRegex(RuntimeError, error):
                        with check_process.CheckProcess(command, self.environment, timeout=1,
                                                 budget=131072, stages=False) as child:
                            child.finish()
                    self.assertLessEqual(len(child.output["stdout"]), 131072)
                else:
                    with check_process.CheckProcess(command, self.environment, stages=False) as child:
                        self.assertEqual(child.finish(), 7)
                        self.assertEqual(child.output["stdout"], b"failed\n")
                self.assert_released(child)
                self.recover()

    def test_late_faults_after_ready_do_not_hide_behind_successful_stage_and_recovery_works(self):
        failures = {"late_overflow": "storage_check_output_limit",
                    "incomplete": "storage_check_incomplete_output",
                    "deadline": "storage_check_child_deadline"}
        for mode, error in failures.items():
            with self.subTest(mode=mode):
                child = None
                with self.assertRaisesRegex(RuntimeError, error):
                    with check_process.CheckProcess([str(self.peer), "create", mode], self.environment,
                                             timeout=1) as child:
                        phase = "await_ready"
                        try:
                            child.send(memoryview(self.key))
                            child.send(memoryview(self.store_id))
                            check_storage.stage(child.line(), "wal_ready")
                            phase = "await_closed"
                            child.send(b"c", eof=True)
                            check_storage.stage(child.line(), "closed")
                            phase = "finish"
                            child.finish()
                        except RuntimeError as failure:
                            raise RuntimeError(
                                f"{failure}; phase={phase} "
                                f"stdout_bytes={len(child.output['stdout'])} "
                                f"stderr_bytes={len(child.output['stderr'])} "
                                f"pending_bytes={len(child.pending)} "
                                f"child_exit_observed={child.process.returncode is not None}"
                            ) from failure
                self.assert_released(child)
                self.assertIsNot(self.recover().process, child.process)

    def test_nonzero_extra_or_unrelated_failure_cannot_qualify_a_new_open(self):
        for mode, error in (("nonzero", "storage_check_child_failed"),
                            ("extra_stage", "storage_check_extra_stage"),
                            ("wrong_rejection", "storage_check_wrong_rejection")):
            with self.subTest(mode=mode):
                with self.assertRaisesRegex(RuntimeError, error):
                    check_storage.invoke(self.peer, self.environment, "open", Path(mode),
                                         memoryview(self.key), memoryview(self.store_id), expected="verified",
                                         errors={"storage_integrity_failed"}
                                         if mode == "wrong_rejection" else None)
                known = check_storage.invoke(self.peer, self.environment, "open", Path("known_rejection"),
                                             memoryview(self.key), memoryview(self.store_id),
                                             errors={"storage_integrity_failed"})
                self.assertEqual(known["rejected"], "storage_integrity_failed")
                recovered = check_storage.invoke(self.peer, self.environment, "open", Path("recovered"),
                                                 memoryview(self.key), memoryview(self.store_id), expected="verified")
                self.assertEqual(recovered["stage"]["stage"], "verified")
                self.assertGreater(known["pid"], 0)
                self.assertGreater(recovered["pid"], 0)

    def test_material_protocol_requires_complete_key_and_independent_store_id_then_recovers(self):
        for key, store_id, error in (
            (b"", b"", "storage_key_input"),
            (memoryview(self.key)[:31], b"", "storage_key_input"),
            (memoryview(self.key), b"", "storage_context_input"),
            (memoryview(self.key), memoryview(self.store_id)[:15], "storage_context_input"),
            (memoryview(self.key), bytes(16), "storage_context_failed"),
        ):
            with self.subTest(error=error, key_bytes=len(key), target_bytes=len(store_id)):
                rejected = check_storage.invoke(self.peer, self.environment, "open", Path("recovered"),
                                                key, store_id, errors={error})
                self.assertEqual(rejected["rejected"], error)
                recovered = check_storage.invoke(self.peer, self.environment, "open", Path("recovered"),
                                                 memoryview(self.key), memoryview(self.store_id),
                                                 expected="verified")
                self.assertEqual(recovered["stage"]["stage"], "verified")

    def test_explicit_post_ready_crash_requires_sigkill_and_eof_before_new_owner_recovers(self):
        with check_process.CheckProcess([str(self.peer), "create", "recovered"], self.environment) as child:
            child.send(memoryview(self.key))
            child.send(memoryview(self.store_id))
            check_storage.stage(child.line(), "wal_ready")
            self.assertIsNone(child.process.poll())
            self.assertEqual(child.crash(), -signal.SIGKILL)
            self.assertEqual(child.process.returncode, -signal.SIGKILL)
            self.assertFalse(child.selector.get_map(), "both output pipes must have reached EOF")
            self.assertFalse(child.lines)
            self.assertFalse(child.pending)
            self.assertFalse(child.output["stderr"])
            self.assertNotIn(b'"closed"', child.output["stdout"])
        self.assert_released(child)
        # This fixture owns only its direct child, so reaping it must also
        # retire the process group. Descendant journeys retain their own order.
        with self.assertRaises(ProcessLookupError):
            os.killpg(child.process.pid, 0)
        self.assertIsNot(self.recover().process, child.process)

    def test_already_exited_clean_or_failed_owner_cannot_qualify_as_injected_crash(self):
        for mode, code in (("exited_zero", 0), ("exited_error", 7)):
            with self.subTest(mode=mode):
                with self.assertRaisesRegex(RuntimeError, "storage_check_crash_not_running"):
                    with check_process.CheckProcess([str(self.peer), "create", mode], self.environment) as child:
                        child.send(memoryview(self.key))
                        child.send(memoryview(self.store_id))
                        check_storage.stage(child.line(), "wal_ready")
                        # Establish actual exit before injection without a timing race.
                        self.assertEqual(child.process.wait(timeout=5), code)
                        child.crash()
                self.assertEqual(child.process.returncode, code)
                self.assert_released(child)
                self.assertIsNot(self.recover().process, child.process)

    def test_crash_output_faults_and_expired_budget_never_qualify_and_fresh_owner_recovers(self):
        for mode, error in (
            ("crash_closed", "storage_check_crash_failed"),
            ("crash_stderr", "storage_check_crash_failed"),
            ("crash_incomplete", "storage_check_incomplete_output"),
            ("crash_overflow", "storage_check_output_limit"),
            ("expired_budget", "storage_check_child_deadline"),
        ):
            with self.subTest(mode=mode):
                written = self.root / "fault-written.pid"
                environment = {**self.environment, "EKDYS_STORAGE_TEST_WRITTEN": str(written)}
                with self.assertRaisesRegex(RuntimeError, error):
                    with check_process.CheckProcess([str(self.peer), "create", mode], environment,
                                             budget=256) as child:
                        child.send(memoryview(self.key))
                        child.send(memoryview(self.store_id))
                        check_storage.stage(child.line(), "wal_ready")
                        if mode == "crash_overflow":
                            # The peer proves the over-budget bytes are already in
                            # its real pipe before the controller injects SIGKILL.
                            child.send(b"f")
                            self.assertEqual(wait_for(written), child.process.pid)
                        try:
                            if mode == "expired_budget":
                                # Expire the existing owner budget deterministically;
                                # neither killing nor cleanup can turn it into success.
                                with patch.object(check_storage.time, "monotonic", return_value=child.deadline):
                                    child.crash()
                            else:
                                child.crash()
                        finally:
                            # The crash owner must reap before any output/deadline
                            # error escapes, while __exit__ has not yet cleaned up.
                            # Read the cached status: poll/wait here would perform
                            # the very ownership work this assertion verifies.
                            self.assertEqual(child.process.returncode, -signal.SIGKILL)
                self.assert_released(child)
                self.assertIsNot(self.recover().process, child.process)

    def test_exited_owner_with_detached_stdio_descendant_is_rejected_and_reaped_before_recovery(self):
        self.peer.write_text(f"#!{sys.executable}\n" + EXITING_FIXTURE)
        environment = {**self.environment, "EKDYS_PROCESS_TEST_DIR": str(self.root),
                       "EKDYS_PROCESS_TEST_EXIT_CODE": "0"}
        try:
            with self.assertRaisesRegex(RuntimeError, "storage_check_live_descendants"):
                with check_process.CheckProcess([str(self.peer)], environment) as child:
                    self.assertEqual(child.finish(), 0)
            self.assert_released(child)
            wait_dead(read_pid(self.root / "child.pid"))
            self.peer.write_text(f"#!{sys.executable}\n" + PEER)
            self.assertIsNot(self.recover().process, child.process)
        finally:
            for name in ("parent.pid", "child.pid"):
                path = self.root / name
                if path.exists():
                    try:
                        os.kill(read_pid(path), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_selector_setup_failure_reclaims_the_started_child_before_recovery(self):
        processes = []
        popen = check_process.subprocess.Popen

        def spawn(*args, **kwargs):
            process = popen(*args, **kwargs)
            processes.append(process)
            return process

        with patch.object(check_process.subprocess, "Popen", side_effect=spawn), \
                patch.object(check_process.selectors, "DefaultSelector", side_effect=OSError("synthetic resource limit")):
            with self.assertRaisesRegex(OSError, "synthetic resource limit"):
                check_process.CheckProcess([str(self.peer), "create", "recovered"], self.environment)
        self.assertEqual(len(processes), 1)
        self.assert_released(SimpleNamespace(process=processes[0]))
        self.assertIsNot(self.recover().process, processes[0])


if __name__ == "__main__":
    unittest.main()
