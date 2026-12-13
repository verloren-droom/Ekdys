import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from scripts import ROOT
from scripts.benchmarks import execution as bench_m1
from scripts.checks import workspace as check_m1
from scripts.ekdys_tools import processes
from scripts.ekdys_tools import rust_toolchain
from scripts.tests.process_fixture import EXITING_FIXTURE, alive, read_pid, wait_dead, wait_for
from scripts.tests.toolchain_fixture import installed_toolchain


FIXTURE = """
import os
from pathlib import Path
import subprocess
import sys
import time

directory = Path(os.environ["EKDYS_PROCESS_TEST_DIR"])
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(600)"])
for name, pid in (("parent.pid", os.getpid()), ("child.pid", child.pid)):
    os.kill(pid, 0)
    temporary = directory / (name + ".tmp")
    temporary.write_text(str(pid))
    temporary.replace(directory / name)
while True:
    time.sleep(1)
"""


BENCHMARK_FIXTURE = """
import json
import os
from pathlib import Path
import select
import sys

release = int(os.environ["EKDYS_BENCH_TEST_RELEASE_FD"])
if not select.select([release], [], [], 5)[0]:
    raise SystemExit(9)
os.read(release, 1)
case = {"scenario": "synthetic", "concurrency": 1, "goodput_per_second": 1.0,
        "success": 1, "started": 1, "load": {"admission_rejected": 0}}
line = ("EKDYS_PERF_JSON " + json.dumps(case) + "\\n").encode()
target = int(os.environ["EKDYS_BENCH_TEST_BYTES"])
sys.stdout.buffer.write(line)
sys.stdout.buffer.write(b" " * (target - len(line)))
sys.stdout.buffer.flush()
Path(os.environ["EKDYS_BENCH_TEST_OBSERVATION"]).write_text(
    json.dumps({"bytes": os.fstat(1).st_size, "pid": os.getpid()}))
"""


SIGNAL_WINDOW_HELPER = """
from scripts.benchmarks import execution as bench_m1
from scripts.ekdys_tools.processes import cleanup_process_group
from unittest.mock import patch

mode, action = os.environ["EKDYS_SIGNAL_WINDOW"].split(":")
# This fault targets the retained ps fallback's Popen constructor specifically.
# Native macOS sampling owns no child process or constructor handoff window.
if action == "sampler":
    bench_m1.sys.platform = "linux"
directory = __import__("pathlib").Path(os.environ["EKDYS_PROCESS_TEST_DIR"])
original_mask = sorted(int(item) for item in signal.pthread_sigmask(signal.SIG_BLOCK, []))
original_popen = __import__("subprocess").Popen
observed, interrupted = [], False

def wait_for_fixture():
    import time
    deadline = time.monotonic() + 5
    while not (directory / "signal-mask.json").exists():
        if time.monotonic() >= deadline:
            raise AssertionError("signal fixture not ready")
        time.sleep(0.01)
    for name in ("parent.pid", "child.pid"):
        os.kill(int((directory / name).read_text()), 0)

def inject(process):
    global interrupted
    if process not in observed:
        observed.append(process)
    selected = (process.args[0] == "ps" if action == "sampler" else
                sys.argv[1] in process.args)
    if selected and not interrupted:
        interrupted = True
        wait_for_fixture()
        os.kill(os.getpid(), signal.SIGTERM)

def trace(frame, event, argument):
    # Select a constructor line after the OS assigned a PID, before Popen has
    # returned to its owner. This fault placement is confined to the test.
    if (event == "line" and frame.f_code.co_name == "_execute_child"
            and frame.f_code.co_filename == original_popen.__init__.__code__.co_filename):
        process = frame.f_locals["self"]
        if process.pid is not None:
            inject(process)
    return trace

def spawn(*args, **kwargs):
    process = original_popen(*args, **kwargs)
    inject(process)
    return process

from scripts.ekdys_tools.processes import exit_on_signal
signal.signal(signal.SIGTERM, exit_on_signal)
exit_code = None
try:
    if mode == "constructor":
        sys.settrace(trace)
    with patch("subprocess.Popen", side_effect=spawn) if mode == "handoff" else __import__("contextlib").nullcontext():
        try:
            if action == "command":
                bench_m1.run_command([sys.executable, sys.argv[1]], os.environ)
            else:
                bench_m1.benchmark(sys.argv[1], "smoke", os.environ)
        except SystemExit as error:
            exit_code = error.code
    sys.settrace(None)
    assert interrupted and exit_code == 143, (interrupted, exit_code)
    leaked = [process.pid for process in observed if process.returncode is None]
    assert not leaked, ("unreaped processes before investigative cleanup", leaked)
    for process in observed:
        for name in ("stdin", "stdout", "stderr"):
            stream = getattr(process, name)
            assert stream is None or stream.closed, ("open pipe", process.pid, name)
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError(("process group survived", process.pid))
    actual_mask = __import__("json").loads((directory / "signal-mask.json").read_text())
    assert actual_mask == original_mask, ("child signal mask changed", actual_mask, original_mask)
    assert bench_m1.run_command([sys.executable, "-c", "print('recovered')"], os.environ) == "recovered\\n"
finally:
    sys.settrace(None)
    original_error, cleanup_errors = sys.exception(), []
    for process in observed:
        # The production owner has already reaped completed objects. Do not
        # signal their numeric groups again after that ownership has ended.
        if process.returncode is None:
            try:
                cleanup_process_group(process)
            except BaseException as error:
                cleanup_errors.append(error)
        for name in ("stdin", "stdout", "stderr"):
            stream = getattr(process, name)
            if stream is not None and not stream.closed:
                try:
                    stream.close()
                except BaseException as error:
                    cleanup_errors.append(error)
    if cleanup_errors:
        if original_error is None:
            raise BaseExceptionGroup("investigative cleanup failed", cleanup_errors)
        for error in cleanup_errors:
            original_error.add_note("investigative cleanup also failed: " + repr(error))
raise SystemExit(exit_code)
"""


@unittest.skipUnless(os.name == "posix", "tool cleanup requires POSIX process groups")
class ToolProcessCleanupTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-process-test-")
        self.root = Path(self.directory.name)
        self.fixture = self.root / "fixture.py"
        self.fixture.write_text(f"#!{sys.executable}\n" + FIXTURE)
        self.fixture.chmod(0o700)
        self.env = os.environ.copy()
        self.env["EKDYS_PROCESS_TEST_DIR"] = str(self.root)

    def tearDown(self):
        for name in ("parent.pid", "child.pid"):
            path = self.root / name
            if path.exists():
                try:
                    pid = read_pid(path)
                    if name == "parent.pid":
                        os.killpg(pid, signal.SIGKILL)
                    else:
                        os.kill(pid, signal.SIGKILL)
                except (OSError, ValueError):
                    pass
        self.directory.cleanup()

    def helper(self, action):
        return [
            sys.executable, "-W", "error::ResourceWarning", "-c",
            "import os,signal,sys; " + action,
            str(self.fixture),
        ]

    def exercise(self, command, *, send_signal=None, expected_code=None, expected_error=None,
                 require_running=True):
        with subprocess.Popen(
            command,
            cwd=ROOT,
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        ) as process:
            try:
                parent = wait_for(self.root / "parent.pid")
                child = wait_for(self.root / "child.pid")
                if require_running:
                    self.assertTrue(alive(parent))
                    self.assertTrue(alive(child))
                if send_signal is not None:
                    process.send_signal(send_signal)
                stdout, stderr = process.communicate(timeout=5)
                if expected_code is not None:
                    self.assertEqual(process.returncode, expected_code, (stdout, stderr))
                else:
                    self.assertNotEqual(process.returncode, 0, (stdout, stderr))
                if expected_error is not None:
                    self.assertIn(expected_error, stderr)
                self.assertNotIn("ResourceWarning", stderr)
                wait_dead(parent)
                wait_dead(child)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()

    def test_command_timeout_kills_direct_process_group(self):
        self.exercise(
            self.helper("from scripts.benchmarks import execution as bench_m1; bench_m1.run_command([sys.executable, sys.argv[1]], os.environ, timeout=1)"),
            expected_error="TimeoutExpired",
        )

    def test_group_exit_barrier_preserves_failures_and_recovers_without_resending_signals(self):
        real_killpg = os.killpg
        completed = []
        # A real direct child is killed and reaped by the production owner.
        # Only the later group-visibility observations and cleanup clock are
        # controlled, so five-second expiry needs no wall-clock delay.
        for mode in ("normal", "briefly_visible", "transient_permission", "operation_error",
                     "deadline", "permission", "signal_permission"):
            children, signals = [], []
            clock = {"now": 100.0, "visible": 2, "permission": 2}
            denied = PermissionError(1, "synthetic group observation denied")
            operation_failure = TimeoutError("synthetic operation failed")

            def signal_group(group, signum):
                self.assertEqual(group, children[0].pid)
                signals.append(signum)
                if signum == signal.SIGKILL:
                    if mode == "signal_permission":
                        raise denied
                    return real_killpg(group, signum)
                self.assertEqual(signum, 0)
                if mode == "permission":
                    raise denied
                if mode == "transient_permission" and clock["permission"]:
                    clock["permission"] -= 1
                    raise denied
                if mode == "deadline":
                    return None
                if mode == "briefly_visible" and clock["visible"]:
                    clock["visible"] -= 1
                    return None
                return real_killpg(group, signum)

            def operation(process):
                children.append(process)
                if not select.select([process.stdout], [], [], 5)[0]:
                    raise AssertionError("cleanup child did not become ready")
                self.assertEqual(process.stdout.readline(), b"ready\n")
                if mode in ("operation_error", "deadline", "permission", "signal_permission"):
                    raise operation_failure
                return "ready"

            def advance(seconds):
                self.assertGreater(seconds, 0)
                self.assertLessEqual(seconds, 0.01)
                clock["now"] += seconds

            fake_time = SimpleNamespace(monotonic=lambda: clock["now"], sleep=advance)
            result, failure = None, None
            try:
                with patch.object(processes.os, "killpg", side_effect=signal_group), \
                        patch.object(processes, "time", fake_time):
                    result = processes.run_process_group(
                        [sys.executable, "-c",
                         "import sys,time; print('ready',flush=True); time.sleep(600)"],
                        operation, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE,
                    )
            except Exception as error:
                failure = error
            finally:
                try:
                    for process in children:
                        # Check the first owner before any rescue can mask a
                        # missing wait after a denied group signal.
                        self.assertIsNotNone(process.returncode,
                                             "original owner left its direct child unreaped")
                        with self.assertRaises(ProcessLookupError):
                            real_killpg(process.pid, 0)
                finally:
                    for process in children:
                        if process.returncode is None:
                            processes.cleanup_process_group(process)
            self.assertEqual(len(children), 1)
            process = children[0]
            with self.assertRaises(ProcessLookupError):
                real_killpg(process.pid, 0)
            recovered = bench_m1.run_command(
                [sys.executable, "-c", "print('recovered')"], self.env, timeout=5,
            )
            completed.append((mode, result, failure, process, signals, clock["now"],
                              denied, operation_failure, recovered))

        for mode, result, failure, process, signals, observed_time, denied, operation_failure, recovered in completed:
            with self.subTest(mode=mode):
                self.assertEqual(process.returncode, -signal.SIGKILL)
                self.assertTrue(all(pipe.closed for pipe in (process.stdin, process.stdout, process.stderr)))
                self.assertEqual(signals.count(signal.SIGKILL), 1)
                self.assertTrue(all(signum in (signal.SIGKILL, 0) for signum in signals))
                self.assertEqual(recovered, "recovered\n")
                if mode == "deadline":
                    self.assertIsInstance(failure, RuntimeError)
                    self.assertEqual(str(failure),
                                     f"process group cleanup exceeded {processes.CLEANUP_TIMEOUT} seconds")
                    self.assertAlmostEqual(observed_time - 100, processes.CLEANUP_TIMEOUT)
                    self.assertIs(failure.__context__, operation_failure)
                    self.assertIsNone(result)
                elif mode == "permission":
                    self.assertIs(failure, denied)
                    self.assertIs(failure.__context__, operation_failure)
                    self.assertAlmostEqual(observed_time - 100, processes.CLEANUP_TIMEOUT)
                    self.assertIsNone(result)
                elif mode == "signal_permission":
                    self.assertIs(failure, denied)
                    self.assertIs(failure.__context__, operation_failure)
                    self.assertEqual(observed_time, 100)
                    self.assertEqual(signals, [signal.SIGKILL, 0])
                    self.assertIsNone(result)
                elif mode == "operation_error":
                    self.assertIs(failure, operation_failure)
                    self.assertIsNone(result)
                else:
                    self.assertIsNone(failure)
                    self.assertEqual(result, ("ready", -signal.SIGKILL, False))
                    if mode in ("briefly_visible", "transient_permission"):
                        self.assertGreater(observed_time, 100)
                    else:
                        self.assertEqual(observed_time, 100)

    def test_initial_group_permission_reaps_owned_child_and_preserves_denial_before_recovery(self):
        real_killpg = os.killpg
        for mode in ("live_permission", "exited_permission", "exiting_permission",
                     "persistent_probe_permission"):
            with self.subTest(mode=mode):
                children, signals = [], []
                clock = {"now": 100.0}
                denied = PermissionError(1, "synthetic initial group signal denied")
                probe_denied = PermissionError(1, "synthetic group observation denied")
                operation_failure = TimeoutError("synthetic operation failed")

                def operation(process):
                    children.append(process)
                    if not select.select([process.stdout], [], [], 5)[0]:
                        raise AssertionError("cleanup child did not become ready")
                    self.assertEqual(process.stdout.readline(), b"ready\n")
                    if mode == "exited_permission":
                        process.stdin.close()
                        self.assertEqual(process.wait(timeout=5), 0)
                        return "completed"
                    raise operation_failure

                def signal_group(group, signum):
                    self.assertEqual(group, children[0].pid)
                    signals.append(signum)
                    if signum == signal.SIGKILL:
                        if mode == "exiting_permission":
                            owner = children[0]
                            self.assertIsNone(owner.poll())
                            owner.stdin.close()
                            self.assertEqual(owner.wait(timeout=5), 0)
                        raise denied
                    self.assertEqual(signum, 0)
                    if mode == "persistent_probe_permission":
                        raise probe_denied
                    return real_killpg(group, signum)

                def advance(seconds):
                    self.assertGreater(seconds, 0)
                    self.assertLessEqual(seconds, 0.01)
                    clock["now"] += seconds

                source = "import sys,time; print('ready',flush=True); " + (
                    "sys.stdin.buffer.read(1)"
                    if mode in ("exited_permission", "exiting_permission") else "time.sleep(600)")
                fake_time = SimpleNamespace(monotonic=lambda: clock["now"], sleep=advance)
                result, failure = None, None
                try:
                    with patch.object(processes.os, "killpg", side_effect=signal_group), \
                            patch.object(processes, "time", fake_time):
                        result = processes.run_process_group(
                            [sys.executable, "-c", source], operation,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                except Exception as error:
                    failure = error
                finally:
                    try:
                        for process in children:
                            self.assertIsNotNone(
                                process.returncode,
                                "original owner left its direct child unreaped before test rescue")
                            with self.assertRaises(ProcessLookupError):
                                real_killpg(process.pid, 0)
                    finally:
                        # Rescue only after the first owner's obligations were
                        # checked. This cannot turn an unreaped-child failure green.
                        for process in children:
                            if process.returncode is None:
                                processes.cleanup_process_group(process)
                self.assertEqual(len(children), 1)
                process = children[0]
                self.assertTrue(all(pipe.closed for pipe in (
                    process.stdin, process.stdout, process.stderr)))
                self.assertEqual(signals.count(signal.SIGKILL), 1)
                self.assertTrue(all(signum in (signal.SIGKILL, 0) for signum in signals))
                if mode == "exited_permission":
                    self.assertIsNone(failure)
                    self.assertEqual(result, ("completed", 0, False))
                    self.assertEqual(signals, [signal.SIGKILL, 0])
                elif mode == "exiting_permission":
                    self.assertIs(failure, operation_failure)
                    self.assertIsNone(result)
                    self.assertEqual(signals, [signal.SIGKILL, 0])
                else:
                    self.assertIs(failure, denied)
                    self.assertIs(failure.__context__, operation_failure)
                    self.assertIsNone(result)
                    self.assertEqual(process.returncode, -signal.SIGKILL)
                    if mode == "persistent_probe_permission":
                        self.assertAlmostEqual(clock["now"]-100, processes.CLEANUP_TIMEOUT)
                    else:
                        self.assertEqual(signals, [signal.SIGKILL, 0])
                        self.assertEqual(clock["now"], 100)
                self.assertEqual(bench_m1.run_command(
                    [sys.executable, "-c", "print('recovered')"], self.env, timeout=5), "recovered\n")

    def exiting_fixture(self, code):
        self.fixture.write_text(f"#!{sys.executable}\n" + EXITING_FIXTURE)
        self.env["EKDYS_PROCESS_TEST_EXIT_CODE"] = str(code)

    def assert_exiting_fixture_reaped(self):
        wait_dead(read_pid(self.root / "parent.pid"))
        wait_dead(read_pid(self.root / "child.pid"))

    def test_check_reports_exited_owner_and_cleans_descendants_before_recovery(self):
        for code in (0, 7):
            with self.subTest(code=code):
                self.exiting_fixture(code)
                with self.assertRaisesRegex(RuntimeError, "live descendants"):
                    check_m1.run_command([sys.executable, str(self.fixture)], self.env, timeout=5)
                self.assert_exiting_fixture_reaped()
                check_m1.run_command([sys.executable, "-c", "pass"], self.env, timeout=5)

    def test_command_reports_exited_owner_and_cleans_descendants_before_recovery(self):
        for code in (0, 7):
            with self.subTest(code=code):
                self.exiting_fixture(code)
                with self.assertRaisesRegex(RuntimeError, "live descendants"):
                    bench_m1.run_command([sys.executable, str(self.fixture)], self.env, timeout=5)
                self.assert_exiting_fixture_reaped()
                self.assertEqual(bench_m1.run_command(
                    [sys.executable, "-c", "print('recovered')"], self.env, timeout=5,
                ), "recovered\n")

    def test_toolchain_lookup_reports_exited_owner_and_cleans_descendants_before_recovery(self):
        self.exiting_fixture(0)
        with self.assertRaisesRegex(RuntimeError, "live descendants"):
            rust_toolchain._tool_path(str(self.fixture), "1.99.1", "cargo", self.env)
        self.assert_exiting_fixture_reaped()
        binary = installed_toolchain(self.root, "pass\n")
        self.assertEqual(
            rust_toolchain._tool_path(str(self.root / "rustup"), "1.99.1", "cargo",
                                     {**self.env, "RUSTUP_TOOLCHAIN": "1.99.1"}),
            binary / "cargo",
        )

    def test_benchmark_records_exited_owner_and_cleans_descendants_before_recovery(self):
        for code in (0, 7):
            with self.subTest(code=code):
                self.exiting_fixture(code)
                result = bench_m1.benchmark(str(self.fixture), "smoke", self.env)
                self.assertEqual(result["exit_code"], code)
                self.assertIn("live descendants", result["failure"])
                self.assert_exiting_fixture_reaped()
                self.assertEqual(bench_m1.run_command(
                    [sys.executable, "-c", "print('recovered')"], self.env, timeout=5,
                ), "recovered\n")

    def test_benchmark_rejects_final_budget_overruns_and_new_commands_recover(self):
        self.fixture.write_text(f"#!{sys.executable}\n" + BENCHMARK_FIXTURE)
        real_popen, real_log = subprocess.Popen, tempfile.TemporaryFile
        real_cleanup = processes.cleanup_process_group
        completed = []
        # These are observed output bytes and a finite synthetic clock, not a
        # performance workload. A real child exits during the mocked sampler.
        journeys = (
            ("normal", 512, 0),
            ("exact_bytes", 1_048_576, 0),
            ("over_bytes", 1_048_577, 0),
            ("recovered_bytes", 512, 0),
            ("exact_time", 512, bench_m1.TIMEOUTS["smoke"]),
            ("over_time", 512, bench_m1.TIMEOUTS["smoke"] + 0.25),
            ("recovered_time", 512, 0),
        )
        for mode, byte_count, elapsed in journeys:
            release_read, release_write = os.pipe()
            children, logs = [], []
            clock = {"now": 100.0}
            observation = self.root / f"{mode}.json"
            environment = {**self.env, "EKDYS_BENCH_TEST_RELEASE_FD": str(release_read),
                           "EKDYS_BENCH_TEST_BYTES": str(byte_count),
                           "EKDYS_BENCH_TEST_OBSERVATION": str(observation)}

            def spawn(*args, **kwargs):
                process = real_popen(*args, **kwargs, pass_fds=(release_read,))
                children.append(process)
                return process

            def temporary_log(*args, **kwargs):
                log = real_log(*args, **kwargs)
                logs.append(log)
                return log

            def sample(pid, measured_elapsed):
                self.assertEqual(pid, children[0].pid)
                self.assertEqual(measured_elapsed, 0)
                os.write(release_write, b"x")
                # The borrowed Popen observes actual completion; production
                # retains ownership of process-group cleanup and the log.
                children[0].wait(timeout=5)
                clock["now"] += elapsed
                return {"parent_rss_kib": 1, "tree_rss_kib": 1, "processes": 1}

            fake_time = SimpleNamespace(monotonic=lambda: clock["now"], sleep=lambda _seconds: None)
            try:
                with patch.object(bench_m1.subprocess, "Popen", side_effect=spawn), \
                        patch.object(bench_m1.tempfile, "TemporaryFile", side_effect=temporary_log), \
                        patch.object(bench_m1, "sample_tree", side_effect=sample) as sampler, \
                        patch.object(processes, "cleanup_process_group", wraps=real_cleanup) as cleanup, \
                        patch.object(bench_m1, "time", fake_time):
                    result = bench_m1.benchmark(str(self.fixture), "smoke", environment)
                actual = json.loads(observation.read_text())
                completed.append((mode, byte_count, elapsed, result, actual,
                                  children[0], logs[0], sampler.call_count, cleanup.call_args_list))
            finally:
                for process in children:
                    real_cleanup(process)
                os.close(release_read)
                os.close(release_write)

        # Finish each refusal and recovery before asserting the journey. Exact
        # byte/time boundaries stay valid under the existing strict '>' budget.
        for mode, byte_count, elapsed, result, actual, process, log, samples, cleanups in completed:
            with self.subTest(mode=mode):
                self.assertEqual(actual, {"bytes": byte_count, "pid": process.pid})
                self.assertEqual(result["exit_code"], 0)
                self.assertEqual(result["wall_seconds"], elapsed)
                self.assertEqual(result["cases"][0]["scenario"], "synthetic")
                self.assertEqual(len(result["cases"]), 1)
                self.assertEqual(samples, 1)
                self.assertEqual(len(cleanups), 1)
                self.assertIs(cleanups[0].args[0], process)
                self.assertTrue(log.closed)
                self.assertIsNotNone(process.returncode)
                if mode.startswith("over_"):
                    self.assertIsNotNone(result["failure"],
                                         f"completed {mode} with {actual['bytes']} bytes at {elapsed}s")
                    self.assertIn("budget", result["failure"])
                else:
                    self.assertIsNone(result["failure"])

    def test_sigterm_handler_cleans_benchmark_and_returns_143(self):
        self.exercise(
                self.helper("from scripts.benchmarks import execution as bench_m1; "
                            "from scripts.ekdys_tools.processes import exit_on_signal; "
                            "signal.signal(signal.SIGTERM, exit_on_signal); "
                        "bench_m1.benchmark(sys.argv[1], 'smoke', os.environ)"),
            send_signal=signal.SIGTERM, expected_code=143,
        )

    def test_sigterm_during_creation_and_owner_handoff_reaps_then_recovers_without_changing_child_mask(self):
        source = FIXTURE.replace(
            "while True:",
            'import json, signal\n(directory / "signal-mask.json").write_text(\n'
            '    json.dumps(sorted(int(item) for item in signal.pthread_sigmask(signal.SIG_BLOCK, []))))\n'
            "while True:",
        )
        self.fixture.write_text(f"#!{sys.executable}\n" + source)
        for mode in ("constructor:sampler", "handoff:benchmark", "handoff:command"):
            with self.subTest(mode=mode):
                for name in ("parent.pid", "child.pid", "signal-mask.json"):
                    (self.root / name).unlink(missing_ok=True)
                self.env["EKDYS_SIGNAL_WINDOW"] = mode
                # This helper observes the live process tree itself, then sends
                # the signal at the exact ownership window before we can poll.
                self.exercise(self.helper(SIGNAL_WINDOW_HELPER), expected_code=143,
                              require_running=False)

    def test_check_timeout_kills_direct_process_group(self):
        self.exercise(
            self.helper("from scripts.checks import workspace as check_m1; check_m1.run_command([sys.executable, sys.argv[1]], os.environ, timeout=1)"),
            expected_error="check exceeded 1 seconds",
        )

    def check_interrupted(self, signum, expected_code):
        # Exercise main(), including its signal registration, with a real first
        # command and descendant. No Rust/Node toolchain or production hook needed.
        installed_toolchain(self.root, FIXTURE)
        self.env["PATH"] = str(self.root) + os.pathsep + self.env.get("PATH", "")
        self.exercise(
            [sys.executable, "-W", "error::ResourceWarning", "-m", "scripts.checks.workspace"],
            send_signal=signum, expected_code=expected_code,
        )

    def test_sigterm_cleans_check_and_returns_143(self):
        self.check_interrupted(signal.SIGTERM, 143)

    def test_sigint_cleans_check(self):
        self.check_interrupted(signal.SIGINT, -signal.SIGINT)


if __name__ == "__main__":
    unittest.main()
