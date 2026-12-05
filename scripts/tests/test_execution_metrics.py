"""Trusted execution observations through normal, failure and recovery flows."""

import copy
import io
import json
import queue
import threading
from types import SimpleNamespace
import unittest

from scripts.ekdys_tools import server_fixture
from scripts.ekdys_tools.execution_metrics import MAX_COUNTER, MAX_REQUEST_ID, correlate_executions, parse_executions


def sample(*, subject="subject:1", request_id=7, elapsed=100):
    return {
        "kind": "client", "subject": subject, "request_id": request_id, "error": None,
        "report": {
            "elapsed_us": elapsed, "prepared_us": 1, "spawn_started_us": 2, "spawn_finished_us": 3,
            "launch_wait_started_us": None, "launch_admitted_us": None,
            "request_finished_us": 4, "response_first_byte_us": 5, "response_complete_us": 6,
            "response_eof_us": 7, "worker_exited_us": 8, "validation_finished_us": 9,
            "cleanup_finished_us": 10, "idle_wait_count": 2, "idle_wait_us": 20,
            "worker": None,
        },
    }


def snapshot(*samples, observed=None):
    return {"observed": len(samples) if observed is None else observed,
            "samples": [*samples, *([None] * (3 - len(samples)))]}


def encoded(value):
    return json.dumps(value, separators=(",", ":"))


class ExecutionMetricsTests(unittest.TestCase):
    def assert_invalid(self, raw):
        with self.assertRaisesRegex(RuntimeError, "^server_executions_invalid$"):
            parse_executions(raw)

    def test_launch_admission_orders_start_and_allows_default_deny_or_cancelled_wait(self):
        direct = sample()
        admitted = sample(request_id=8)
        admitted["report"].update(launch_wait_started_us=1, launch_admitted_us=2)
        for current in (direct, admitted):
            self.assertEqual(parse_executions(encoded(snapshot(current))), snapshot(current))
        for changes in (
            {"launch_admitted_us": 1},
            {"launch_wait_started_us": 1},
            {"launch_wait_started_us": 2, "launch_admitted_us": 1},
            {"launch_wait_started_us": 3, "launch_admitted_us": 3},
            {"launch_wait_started_us": False, "launch_admitted_us": 1},
            {"launch_wait_started_us": -1, "launch_admitted_us": 1},
            {"launch_wait_started_us": 1, "launch_admitted_us": MAX_COUNTER + 1},
        ):
            broken = copy.deepcopy(direct)
            broken["report"].update(changes)
            self.assert_invalid(encoded(snapshot(broken)))
        for name in ("launch_wait_started_us", "launch_admitted_us"):
            missing = copy.deepcopy(direct)
            del missing["report"][name]
            self.assert_invalid(encoded(snapshot(missing)))
        cancelled = sample()
        cancelled["error"] = "worker_cancelled"
        cancelled["report"] = dict.fromkeys(cancelled["report"])
        cancelled["report"].update(elapsed_us=10, prepared_us=1, launch_wait_started_us=2,
                                   idle_wait_count=0, idle_wait_us=0)
        self.assertEqual(parse_executions(encoded(snapshot(cancelled))), snapshot(cancelled))

    def test_owned_control_preserves_subject_identity_rejects_bad_reply_then_recovers(self):
        first = snapshot(sample(subject="subject:1"), sample(subject="subject:2"))
        malformed = encoded(first).replace('"elapsed_us":100', '"elapsed_us":100,"elapsed_us":101', 1)
        recovered = sample(request_id=8)
        recovered["error"] = "worker_protocol"
        recovered["report"].update(response_first_byte_us=None, response_complete_us=None)
        final = snapshot(recovered, observed=3)
        server_process = server_fixture.ServerProcess.__new__(server_fixture.ServerProcess)
        with io.BytesIO() as output, io.BytesIO((encoded(first) + "\n" + malformed + "\n"
                                               + encoded(final) + "\n").encode()) as incoming:
            server_process.process = SimpleNamespace(stdin=output, stdout=incoming)
            server_process.lines = queue.Queue(maxsize=4)
            server_process.reader_lock = threading.Lock()
            server_process.reader_error = None
            server_process.read_lines()
            self.assertEqual(server_process.executions(), first)
            with self.assertRaisesRegex(RuntimeError, "^server_executions_invalid$"):
                server_process.executions()
            self.assertEqual(server_process.executions(), final)
            self.assertEqual(output.getvalue(), b"executions\n" * 3)
            self.assertTrue(server_process.lines.empty())
            with self.assertRaisesRegex(RuntimeError, "^server_control_closed$"):
                server_process.executions()

    def test_unknown_duplicate_and_mistyped_data_never_becomes_an_observation(self):
        valid = snapshot(sample())
        invalid = ["not-json", "null", "[]", '{"observed":0,"observed":0,"samples":[null,null,null]}']
        for path, replacement in (
            (("observed",), True), (("observed",), -1), (("observed",), MAX_COUNTER + 1),
            (("observed",), 0), (("samples",), []), (("samples",), [None] * 4),
            (("samples", 0, "kind"), "unknown"), (("samples", 0, "kind"), []),
            (("samples", 0, "subject"), True), (("samples", 0, "subject"), 0),
            (("samples", 0, "subject"), None), (("samples", 0, "subject"), 1),
            (("samples", 0, "subject"), "subject:"), (("samples", 0, "subject"), "subject:UPPER"),
            (("samples", 0, "subject"), "plugin.id"), (("samples", 0, "subject"), "subject:" + "a" * 57), (("samples", 0, "request_id"), True),
            (("samples", 0, "request_id"), 0), (("samples", 0, "request_id"), MAX_REQUEST_ID + 1),
            (("samples", 0, "error"), "private content"), (("samples", 0, "error"), "é"),
            (("samples", 0, "error"), "x" * 65), (("samples", 0, "error"), []),
            (("samples", 0, "report", "elapsed_us"), None),
            (("samples", 0, "report", "elapsed_us"), 100.0),
            (("samples", 0, "report", "prepared_us"), True),
            (("samples", 0, "report", "prepared_us"), -1),
            (("samples", 0, "report", "prepared_us"), MAX_COUNTER + 1),
            (("samples", 0, "report", "idle_wait_count"), False),
            (("samples", 0, "report", "idle_wait_us"), float("nan")),
        ):
            current = copy.deepcopy(valid)
            target = current
            for key in path[:-1]:
                target = target[key]
            target[path[-1]] = replacement
            invalid.append(encoded(current))
        for path in ((), ("samples", 0), ("samples", 0, "report")):
            current = copy.deepcopy(valid)
            target = current
            for key in path:
                target = target[key]
            target["unrecognized"] = "must_not_escape"
            invalid.append(encoded(current))
        for raw in invalid:
            with self.subTest(raw_index=invalid.index(raw)):
                self.assert_invalid(raw)
        self.assertEqual(parse_executions(encoded(valid)), valid)

    def test_worker_stages_reject_damaged_control_observations_then_recover_without_mixing_clocks(self):
        first = sample()
        # Worker times start at a separate process-local origin. Even a larger
        # value cannot be compared with a parent time from the same sample.
        first["report"]["worker"] = {
            "request_read_us": 1000, "limits_applied_us": 1000, "evaluation_finished_us": MAX_COUNTER,
        }
        damaged = []
        missing = copy.deepcopy(first)
        del missing["report"]["worker"]
        damaged.append(encoded(snapshot(missing)))
        # Error reports may omit parent stages, but worker metadata can only be
        # retained after the complete response has actually been decoded.
        for missing_stage in ("response_complete_us", "validation_finished_us"):
            incomplete = copy.deepcopy(first)
            incomplete["error"] = "worker_protocol"
            incomplete["report"][missing_stage] = None
            damaged.append(encoded(snapshot(incomplete)))
        for worker in (
            {}, {"request_read_us": 1, "limits_applied_us": 2},
            {"request_read_us": 1, "limits_applied_us": 2, "evaluation_finished_us": 3, "extra": 4},
            {"request_read_us": True, "limits_applied_us": 2, "evaluation_finished_us": 3},
            {"request_read_us": -1, "limits_applied_us": 2, "evaluation_finished_us": 3},
            {"request_read_us": 1.0, "limits_applied_us": 2, "evaluation_finished_us": 3},
            {"request_read_us": 1, "limits_applied_us": None, "evaluation_finished_us": 3},
            {"request_read_us": 1, "limits_applied_us": 2, "evaluation_finished_us": MAX_COUNTER + 1},
            {"request_read_us": 1, "limits_applied_us": 2, "evaluation_finished_us": 3},
            {"request_read_us": 3, "limits_applied_us": 1, "evaluation_finished_us": 2},
            False, [], "private content",
        ):
            broken = copy.deepcopy(first)
            broken["report"]["worker"] = worker
            damaged.append(encoded(snapshot(broken)))
        damaged.append(encoded(snapshot(first)).replace('"request_read_us":1000',
                                                        '"request_read_us":1000,"request_read_us":1001', 1))
        recovered = sample(request_id=8)
        recovered["report"]["worker"] = {
            "request_read_us": 1, "limits_applied_us": 0, "evaluation_finished_us": 2,
        }
        final = snapshot(recovered, observed=2)
        replies = [encoded(snapshot(first)), *damaged, encoded(final)]
        server_process = server_fixture.ServerProcess.__new__(server_fixture.ServerProcess)
        with io.BytesIO() as output, io.BytesIO(("\n".join(replies) + "\n").encode()) as incoming:
            server_process.process = SimpleNamespace(stdin=output, stdout=incoming)
            server_process.lines = queue.Queue(maxsize=len(replies))
            server_process.reader_lock = threading.Lock()
            server_process.reader_error = None
            server_process.read_lines()
            self.assertEqual(server_process.executions(), snapshot(first))
            for index in range(len(damaged)):
                with self.subTest(reply=index), self.assertRaisesRegex(RuntimeError, "^server_executions_invalid$"):
                    server_process.executions()
            self.assertEqual(server_process.executions(), final)
            self.assertEqual(output.getvalue(), b"executions\n" * len(replies))
            self.assertTrue(server_process.lines.empty())
            with self.assertRaisesRegex(RuntimeError, "^server_control_closed$"):
                server_process.executions()

    def test_partial_stages_distinguish_spawn_failure_truncation_and_success(self):
        spawned = sample()
        spawned["error"] = "worker_spawn"
        for name in spawned["report"]:
            if name not in ("elapsed_us", "prepared_us", "spawn_started_us", "spawn_finished_us"):
                spawned["report"][name] = 0 if name.startswith("idle_") else None
        truncated = sample(request_id=8)
        truncated["error"] = "worker_protocol"
        truncated["report"]["response_complete_us"] = None
        # Child exit can precede request completion, response bytes and EOF.
        success = sample(request_id=9)
        success["report"]["worker_exited_us"] = 3
        current = snapshot(spawned, truncated, success)
        self.assertEqual(parse_executions(encoded(current)), current)
        bad_changes = (
            {"prepared_us": None}, {"spawn_started_us": 0}, {"spawn_finished_us": 1},
            {"request_finished_us": 2}, {"response_first_byte_us": 2},
            {"response_complete_us": 4}, {"response_eof_us": 5},
            {"worker_exited_us": 2}, {"validation_finished_us": 6},
            {"cleanup_finished_us": 8}, {"elapsed_us": 9},
            {"idle_wait_count": 0}, {"idle_wait_us": 101},
        )
        for changes in bad_changes:
            broken = sample()
            broken["report"].update(changes)
            with self.subTest(fields=tuple(changes)):
                self.assert_invalid(encoded(snapshot(broken)))
        missing = sample()
        missing["report"]["cleanup_finished_us"] = None
        self.assert_invalid(encoded(snapshot(missing)))

    def test_bounded_sample_selection_and_saturated_control_line(self):
        for invalid in (
            {"observed": 1, "samples": [None, sample(), None]},
            snapshot(sample(elapsed=100), sample(request_id=8, elapsed=101)),
            snapshot(sample(), sample()),
        ):
            self.assert_invalid(encoded(invalid))
        saturated = []
        for subject, request_id in (("subject:" + "a" * 56, MAX_REQUEST_ID), ("subject:" + "b" * 56, MAX_REQUEST_ID),
                                    ("subject:" + "a" * 56, MAX_REQUEST_ID - 1)):
            current = sample(subject=subject, request_id=request_id)
            current["error"] = "x" * 64
            current["report"] = dict.fromkeys(current["report"], MAX_COUNTER)
            current["report"]["worker"] = dict.fromkeys(
                ("request_read_us", "limits_applied_us", "evaluation_finished_us"), MAX_COUNTER,
            )
            saturated.append(current)
        value = snapshot(*saturated, observed=MAX_COUNTER)
        raw = encoded(value)
        self.assertLessEqual(len(raw.encode()) + 1, server_fixture.MAX_CONTROL_LINE_BYTES)
        self.assertEqual(parse_executions(raw), value)
        exact = raw + " " * (server_fixture.MAX_CONTROL_LINE_BYTES - len(raw.encode()) - 1) + "\n"
        self.assertEqual(parse_executions(exact), value)
        self.assert_invalid(exact + " ")
        for kind in ("initialization", "extension", "application_invocation"):
            current = sample()
            current.update(kind=kind, subject=None, request_id=None)
            self.assertEqual(parse_executions(encoded(snapshot(current)))["samples"][0], current)
            current["subject"] = 1
            self.assert_invalid(encoded(snapshot(current)))

    def test_correlations_never_substitute_history_or_the_other_subject(self):
        old = sample(request_id=7, elapsed=300)
        peer = sample(subject="subject:2", request_id=8, elapsed=200)
        current = sample(request_id=9)
        before = snapshot(old)
        after = snapshot(old, peer, current, observed=4)
        diagnostics = {"slowest": [{"request_id": request_id} for request_id in (7, 8, 9, 10)]}
        correlated = correlate_executions(diagnostics, before, after, subject="subject:1")
        self.assertEqual([entry["executor_sample"] for entry in correlated["slowest"]],
                         [None, None, current, None])
        self.assertEqual(diagnostics, {"slowest": [{"request_id": request_id} for request_id in (7, 8, 9, 10)]})
        with self.assertRaisesRegex(RuntimeError, "^server_executions_invalid$"):
            correlate_executions(diagnostics, after, before, subject="subject:1")
        self.assertIn("not load-window peaks", correlated["execution_sample_semantics"])


if __name__ == "__main__":
    unittest.main()
