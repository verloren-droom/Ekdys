"""Failure-path ownership checks for the native server fixture."""
import copy
import io
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from scripts.ekdys_tools import server_fixture


SERVER_FIXTURE = r"""
import hashlib
import json
import os
import signal
import sys
from pathlib import Path

payload = json.loads(Path(sys.argv[4]).read_text())["payload"]
if sys.argv[1] != "--serve" or sys.argv[7] != hashlib.sha256(payload.encode("utf-8")).hexdigest():
    sys.exit(3)
print("control_challenge " + json.dumps({"administrator": "administrator:owner", "nonce": "f" * 64,
      "configurationHash": hashlib.sha256(payload.encode("utf-8")).hexdigest()}), flush=True)
if sys.stdin.readline() != "authenticate " + "d" * 128 + "\n":
    sys.exit(2)
print("control_authenticated", flush=True)
for _ in range(4):
    sys.stdin.readline()
print("ready localhost:4444", flush=True)
quit_code = 0
ignore_quit = False
quit_output = b""
for command in sys.stdin:
    command = command.strip()
    if command == "metrics":
        print(json.dumps({"accepted": 1}), flush=True)
    elif command == "exact-multibyte":
        print("界" * 1365, flush=True)
    elif command == "full-multibyte":
        sys.stdout.write("界" * 1365 + "x")
        sys.stdout.flush()
    elif command == "oversized-multibyte":
        sys.stdout.write("界" * 1366)
        sys.stdout.flush()
    elif command == "eof":
        break
    elif command == "oversized":
        sys.stdout.write("x" * 4096)
        sys.stdout.flush()
    elif command == "encoding":
        os.write(sys.stdout.fileno(), b"\xff\n")
    elif command == "fail-quit":
        quit_code = 7
        print("control_ok", flush=True)
    elif command == "ignore-quit":
        ignore_quit = True
        print("control_ok", flush=True)
    elif command == "exit-failed":
        print("control_ok", flush=True)
        sys.exit(7)
    elif command == "close-input":
        os.close(0)
        print("control_ok", flush=True)
        signal.pause()
    elif command in ("quit-complete-line", "quit-invalid-encoding", "quit-full-line",
                     "quit-incomplete-line", "quit-queue-full"):
        quit_output = {
            "quit-complete-line": b"control_ok\n",
            "quit-invalid-encoding": b"\xff\n",
            "quit-full-line": b"x" * 4096,
            "quit-incomplete-line": b"synthetic terminal fragment",
            "quit-queue-full": b"control_ok\n" * 129,
        }[command]
        print("control_ok", flush=True)
    elif command == "quit":
        if not ignore_quit:
            sys.stdout.buffer.write(quit_output)
            sys.stdout.buffer.flush()
            sys.exit(quit_code)
"""


@unittest.skipUnless(os.name == "posix", "server cleanup requires POSIX process groups")
class ServerCleanupTests(unittest.TestCase):
    def setUp(self):
        # Management-only child fixtures isolate stream and process ownership;
        # provisioning/TLS suites exercise real checkpoint initialization.
        checkpoint = patch.object(server_fixture, "initialize_credentials_checkpoint")
        checkpoint.start()
        self.addCleanup(checkpoint.stop)
        signer = patch.object(server_fixture, "_sign_bootstrap_payload", return_value={
            "publicKey": "a" * 64, "signature": "b" * 128,
        })
        signer.start()
        self.addCleanup(signer.stop)
        control = patch.object(server_fixture, "_sign_control_request", return_value={
            "publicKey": "c" * 64, "signature": "d" * 128,
        })
        control.start()
        self.addCleanup(control.stop)

    @staticmethod
    def server_process_fixture(directory):
        server = directory / "server.py"
        server.write_text(f"#!{sys.executable}\n" + SERVER_FIXTURE)
        server.chmod(0o700)
        return server

    def assert_server_closed(self, server_process, process):
        self.assertIsNotNone(process.poll())
        self.assertTrue(process.stdin.closed)
        self.assertTrue(process.stdout.closed)
        self.assertFalse(server_process.reader.is_alive())
        self.assertIsNone(server_process.process)

    @staticmethod
    def stream_server(stream, capacity=128):
        server_process = server_fixture.ServerProcess.__new__(server_fixture.ServerProcess)
        server_process.process = SimpleNamespace(stdout=stream)
        server_process.lines = queue.Queue(maxsize=capacity)
        server_process.reader_lock = threading.Lock()
        server_process.reader_error = None
        return server_process

    def test_control_stream_rejects_loss_broken_lines_and_read_errors_without_echoing_data(self):
        class FailedStream:
            def readline(self, _limit):
                raise OSError("private diagnostic")

        for encoded, expected in (
            (b"x" * 4094 + b"\r\n", ["x" * 4094]),
            (b"control_ok\nmetrics_ok\n", ["control_ok", "metrics_ok"]),
        ):
            with io.BytesIO(encoded) as stream:
                server_process = self.stream_server(stream)
                server_process.read_lines()
                for response in expected:
                    self.assertEqual(server_process.line(), response)
                with self.assertRaisesRegex(RuntimeError, "^server_control_closed$"):
                    server_process.line()

        cases = (
            (io.BytesIO(b"private response\n" * 3), 2, "server_control_queue_full"),
            (io.BytesIO(b"private partial"), 128, "server_control_incomplete_line"),
            (io.BytesIO(b"x" * 4096), 128, "server_control_line_limit"),
            (io.BytesIO(("字" * 1400 + "\n").encode()), 128, "server_control_line_limit"),
            (io.BytesIO(b"x" * 4095 + b"\r\n"), 128, "server_control_line_limit"),
            (io.BytesIO(("界" * 1365).encode() + b"\xe7"), 128, "server_control_line_limit"),
            (io.BytesIO(b"\xff"), 128, "server_control_incomplete_line"),
            (io.BytesIO(b"\xff\n"), 128, "server_control_read_failed"),
            (io.BytesIO(b"private partial\r"), 128, "server_control_incomplete_line"),
            (FailedStream(), 128, "server_control_read_failed"),
        )
        for stream, capacity, code in cases:
            with self.subTest(code=code):
                server_process = self.stream_server(stream, capacity)
                server_process.read_lines()
                for _ in range(2):
                    with self.assertRaises(RuntimeError) as raised:
                        server_process.line()
                    self.assertEqual(str(raised.exception), code)

    def test_owned_control_reads_metrics_fails_closes_and_recovers_with_a_new_server(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-control-test-") as directory:
            root = Path(directory)
            server = self.server_process_fixture(root)
            for command, code in (("eof", "server_control_closed"), ("oversized", "server_control_line_limit"),
                                  ("encoding", "server_control_read_failed")):
                with self.subTest(command=command):
                    server_process = server_fixture.ServerProcess(server, Path(sys.executable), root)
                    process = server_process.process
                    try:
                        self.assertEqual(server_process.metrics(), {"accepted": 1})
                        with self.assertRaises(RuntimeError) as raised:
                            server_process.control(command)
                        self.assertEqual(str(raised.exception), code)
                    finally:
                        server_process.close()
                    self.assert_server_closed(server_process, process)
                    recovered = server_fixture.ServerProcess(server, Path(sys.executable), root)
                    try:
                        self.assertEqual(recovered.metrics(), {"accepted": 1})
                        recovered.shutdown()
                    finally:
                        recovered.close()

    def test_multibyte_control_lines_reject_at_the_byte_budget_before_close_then_recover(self):
        completed = []
        with tempfile.TemporaryDirectory(prefix="ekdys-control-bytes-test-") as directory:
            root = Path(directory)
            server = self.server_process_fixture(root)
            for command in ("full-multibyte", "oversized-multibyte"):
                server_process = server_fixture.ServerProcess(server, Path(sys.executable), root)
                process = server_process.process
                response, error = None, None
                try:
                    metrics = server_process.metrics()
                    process.stdin.write(b"exact-multibyte\n")
                    process.stdin.flush()
                    exact = server_process.line(timeout=1)
                    process.stdin.write((command + "\n").encode())
                    process.stdin.flush()
                    try:
                        response = server_process.line(timeout=1)
                    except RuntimeError as failure:
                        error = str(failure)
                    observed_owner = (process.poll(), process.stdin.closed, process.stdout.closed)
                finally:
                    # The server stays in its command loop with stdout open.
                    # Close and join before checking the bounded observation.
                    server_process.close()
                recovered = server_fixture.ServerProcess(server, Path(sys.executable), root)
                recovery_process = recovered.process
                try:
                    recovery_metrics = recovered.metrics()
                    recovered.shutdown()
                finally:
                    recovered.close()
                completed.append((command, metrics, exact, response, error, observed_owner, server_process, process,
                                  recovery_metrics, recovered, recovery_process))

        for (command, metrics, exact, response, error, observed_owner, server_process, process,
             recovery_metrics, recovered, recovery_process) in completed:
            with self.subTest(command=command):
                self.assert_server_closed(server_process, process)
                self.assert_server_closed(recovered, recovery_process)
                self.assertEqual(metrics, {"accepted": 1})
                self.assertEqual(exact, "界" * 1365,
                                 "4095 UTF-8 content bytes plus a newline must remain valid")
                self.assertIsNone(response)
                self.assertEqual(error, "server_control_line_limit",
                                 "a full or oversized byte line must fail while stdout stays open")
                self.assertEqual(observed_owner, (None, False, False),
                                 "the line failure must precede process exit and pipe closure")
                self.assertEqual(recovery_metrics, {"accepted": 1})

    def test_successful_shutdown_rejects_failed_early_and_forced_exits_then_a_new_server_recovers(self):
        completed = []
        with tempfile.TemporaryDirectory(prefix="ekdys-server-shutdown-test-") as directory:
            root = Path(directory)
            server = self.server_process_fixture(root)
            normal = server_fixture.ServerProcess(server, Path(sys.executable), root)
            normal_process = normal.process
            try:
                normal_metrics = normal.metrics()
                normal.shutdown()
            finally:
                normal.close()
            for command, expected in (
                ("fail-quit", "server_shutdown_failed"),
                ("exit-failed", "server_exited_before_shutdown"),
                ("ignore-quit", "server_shutdown_timeout"),
                ("close-input", "server_pipe_cleanup_failed"),
            ):
                server_process = server_fixture.ServerProcess(server, Path(sys.executable), root)
                process = server_process.process
                try:
                    metrics = server_process.metrics()
                    server_process.control(command)
                    if command == "exit-failed":
                        process.wait(timeout=5)
                    error = None
                    try:
                        server_process.shutdown()
                    except RuntimeError as failure:
                        error = str(failure)
                finally:
                    server_process.close()
                recovered = server_fixture.ServerProcess(server, Path(sys.executable), root)
                recovery_process = recovered.process
                try:
                    recovery_metrics = recovered.metrics()
                    recovered.shutdown()
                finally:
                    recovered.close()
                completed.append((command, expected, metrics, error, server_process, process,
                                  recovery_metrics, recovered, recovery_process))

        self.assert_server_closed(normal, normal_process)
        self.assertEqual(normal_metrics, {"accepted": 1})
        self.assertEqual(normal_process.returncode, 0)
        for (command, expected, metrics, error, server_process, process,
             recovery_metrics, recovered, recovery_process) in completed:
            with self.subTest(command=command):
                self.assert_server_closed(server_process, process)
                self.assert_server_closed(recovered, recovery_process)
                self.assertEqual(metrics, {"accepted": 1})
                self.assertEqual(error, expected)
                self.assertNotEqual(process.returncode, 0)
                self.assertEqual(recovery_metrics, {"accepted": 1})
                self.assertEqual(recovery_process.returncode, 0)

    def test_shutdown_preserves_reader_failures_after_zero_exit_then_a_new_server_recovers(self):
        completed = []
        with tempfile.TemporaryDirectory(prefix="ekdys-shutdown-stream-test-") as directory:
            root = Path(directory)
            server = self.server_process_fixture(root)
            for command, expected in (
                ("quit-complete-line", None),
                ("quit-invalid-encoding", "server_control_read_failed"),
                ("quit-full-line", "server_control_line_limit"),
                ("quit-incomplete-line", "server_control_incomplete_line"),
                ("quit-queue-full", "server_control_queue_full"),
            ):
                server_process = server_fixture.ServerProcess(server, Path(sys.executable), root)
                process = server_process.process
                try:
                    metrics = server_process.metrics()
                    # Configuration acknowledges normally; only quit emits the
                    # terminal bytes, so failure cannot precede shutdown.
                    server_process.control(command)
                    error = None
                    try:
                        server_process.shutdown()
                    except RuntimeError as failure:
                        error = str(failure)
                finally:
                    server_process.close()
                recovered = server_fixture.ServerProcess(server, Path(sys.executable), root)
                recovery_process = recovered.process
                try:
                    recovery_metrics = recovered.metrics()
                    recovered.shutdown()
                finally:
                    recovered.close()
                completed.append((command, expected, metrics, error, server_process, process,
                                  recovery_metrics, recovered, recovery_process))

        # Finish every fault/recovery and release all owners before assertions,
        # including when the old implementation silently accepts every fault.
        for (command, expected, metrics, error, server_process, process,
             recovery_metrics, recovered, recovery_process) in completed:
            with self.subTest(command=command):
                self.assert_server_closed(server_process, process)
                self.assert_server_closed(recovered, recovery_process)
                self.assertEqual(process.returncode, 0, "stream failure must survive a successful process exit")
                self.assertEqual(recovery_process.returncode, 0)
                self.assertEqual(metrics, {"accepted": 1})
                self.assertEqual(recovery_metrics, {"accepted": 1})
                self.assertEqual(server_process.reader_error, expected or "server_control_closed")
                self.assertEqual(recovered.reader_error, "server_control_closed")
                self.assertEqual(error, expected)



    def test_reader_join_failure_still_closes_server_pipes(self):
        process = subprocess.Popen(
            [sys.executable, "-c", "import sys; sys.stdin.readline()"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, start_new_session=True,
        )
        server_process = server_fixture.ServerProcess.__new__(server_fixture.ServerProcess)
        server_process.process = process
        server_process.reader = Mock()
        server_process.reader.join.side_effect = RuntimeError("reader join failed")
        try:
            with self.assertRaisesRegex(RuntimeError, "reader join failed"):
                server_process.close()
            self.assertIsNotNone(process.poll())
            self.assertTrue(process.stdin.closed)
            self.assertTrue(process.stdout.closed)
            self.assertIsNone(server_process.process)
        finally:
            server_fixture.cleanup_process_group(process)
            process.stdin.close()
            process.stdout.close()




NETWORK_COUNTERS = (
    "tcp_accepted", "connection_limit_rejected", "network_policy_rejected", "accept_rate_rejected", "spawn_failed", "connection_failed",
    "tls_failed", "http_rejected", "login_rate_rejected", "websocket_opened",
    "message_rate_rejected", "inbound_byte_rate_rejected", "input_received", "input_enqueued", "input_queue_full",
    "input_queue_disconnected", "input_backpressure", "connect_queue_full", "connect_queue_disconnected", "data_write_failed",
)


class ControlBudgetTests(unittest.TestCase):
    @staticmethod
    def empty_metrics():
        empty_timing = lambda: {"count": 0, "total_us": 0, "max_us": 0}
        return {
            **{name: {"depth": 0, "peak_depth": 0, "peak_queue_depth": 0,
                      "full": 0, "enqueued": 0, "dequeued": 0, "discarded": 0,
                      "active_queues": 1, "wait": empty_timing()}
               for name in ("actor_queue", "outbound_queue")},
            "accepted": 0, "rejected": 0, "application_execution": empty_timing(),
            "pipeline": {"input_dequeued": 0, "input_stale": 0, "session_closed": 0,
                         "dispatch": empty_timing(), "fanout": empty_timing()},
            "network": {**dict.fromkeys(NETWORK_COUNTERS, 0),
                        "tls_handshake": empty_timing(), "data_write": empty_timing()},
        }


    def test_trusted_control_preserves_paired_errors_within_line_budget(self):
        snapshot = self.empty_metrics()
        deadline_report = {
            "stage": "response_validation", "elapsed_ms": 0,
            "spawn_started_ms": 0, "spawn_finished_ms": 0,
            "request_frame_bytes": 0, "request_written": 0,
            "response_received": 0, "response_frame_bytes": 0,
            "response_eof": False, "worker_exited": False,
        }
        snapshot.update(extension_dropped=0, extension_failed=0, extension_committed=0,
                        extension_queue_peak=0, extension_inflight=0,
                        application_last_error={"code": "application_" + "x" * 52,
                                                "deadline_report": copy.deepcopy(deadline_report)},
                        extension_last_error={"code": "extension_" + "x" * 54,
                                              "deadline_report": copy.deepcopy(deadline_report)})

        def saturate(record):
            for key, value in record.items():
                if isinstance(value, dict):
                    saturate(value)
                elif type(value) is int:
                    record[key] = (1 << 64) - 1

        saturate(snapshot)
        ordinary = copy.deepcopy(snapshot)
        ordinary["application_last_error"] = {"code": "invalid_application_output", "deadline_report": None}
        ordinary["extension_last_error"] = {"code": "script_execution", "deadline_report": None}
        encoded = [(json.dumps(value, separators=(",", ":")) + "\n").encode("utf-8")
                   for value in (snapshot, ordinary)]
        for line in encoded:
            self.assertGreater(len(line), 2048, "the expanded schema exceeds the previous control-line budget")
            self.assertLessEqual(len(line), server_fixture.MAX_CONTROL_LINE_BYTES,
                                 "all saturated integers and both diagnostics must fit one control line including LF")
        server_process = server_fixture.ServerProcess.__new__(server_fixture.ServerProcess)
        with io.BytesIO(b"".join(encoded)) as stream:
            server_process.process = SimpleNamespace(stdout=stream)
            server_process.lines = queue.Queue(maxsize=2)
            server_process.reader_lock = threading.Lock()
            server_process.reader_error = None
            server_process.read_lines()
        for expected in (snapshot, ordinary):
            decoded = json.loads(server_process.line())
            self.assertEqual(decoded, expected)
            for name in ("application_last_error", "extension_last_error"):
                self.assertEqual(set(decoded[name]), {"code", "deadline_report"})
                report = decoded[name]["deadline_report"]
                if report is not None:
                    self.assertEqual(len(decoded[name]["code"]), 64)
                    self.assertIs(report["response_eof"], False)
                    self.assertIs(report["worker_exited"], False)
        self.assertTrue(server_process.lines.empty(), "each metrics response must remain one separate control line")
        self.assertEqual(server_process.reader_error, "server_control_closed")


if __name__ == "__main__":
    unittest.main()
