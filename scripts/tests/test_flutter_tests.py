"""The process status and Flutter completion event must agree."""
import json
from pathlib import Path
import subprocess
import unittest

from scripts.checks.flutter_tests import run_flutter_tests


class FlutterTestCompletionTests(unittest.TestCase):
    def run_events(self, *events):
        def execute(command):
            self.assertEqual(command[:4], ["flutter", "--suppress-analytics", "test", "--no-pub"])
            self.assertFalse(any(arg.startswith("--concurrency") for arg in command))
            self.assertEqual(command[-1], "test/example_test.dart")
            path = Path(command[4].removeprefix("--file-reporter=json:"))
            self.addCleanup(lambda: self.assertFalse(path.exists()))
            path.write_text("".join(json.dumps(event) + "\n" for event in events), encoding="utf-8")

        run_flutter_tests("flutter", "test/example_test.dart", execute=execute)

    def test_only_a_completed_run_with_real_tests_passes(self):
        test = {"type": "testDone", "hidden": False, "skipped": False}
        done = {"type": "done", "success": True}
        for events in [[], [test], [done], [test, dict(done, success=None)],
                       [test, dict(done, success=False)], [dict(test, skipped=True), done],
                       [dict(test, hidden=True), done]]:
            with self.subTest(events=events), self.assertRaises(RuntimeError):
                self.run_events(*events)
        self.run_events(dict(test, hidden=True), test, done)

    def test_missing_or_truncated_report_is_a_failure(self):
        with self.assertRaisesRegex(RuntimeError, "Cannot read Flutter test report"):
            run_flutter_tests("flutter", execute=lambda command: None)

        for data in [b'{"type":', b'{"type":"testDone"}', b'null', b'\xff']:
            def execute(command):
                path = Path(command[4].removeprefix("--file-reporter=json:"))
                path.write_bytes(data)

            with self.subTest(data=data), self.assertRaisesRegex(RuntimeError, "Invalid Flutter test report"):
                run_flutter_tests("flutter", execute=execute)

    def test_process_failure_is_not_masked_by_report_validation(self):
        def failed(command):
            raise subprocess.CalledProcessError(7, command)

        with self.assertRaises(subprocess.CalledProcessError):
            run_flutter_tests("flutter", execute=failed)
