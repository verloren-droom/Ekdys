"""Run Flutter tests and require completion even if Flutter exits zero on SIGINT."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def verify_completion(report):
    completed = 0
    last = None
    try:
        with report.open(encoding="utf-8") as events:
            for line in events:
                last = json.loads(line)
                if last["type"] == "testDone" and not last["hidden"] and not last["skipped"]:
                    completed += 1
    except OSError as error:
        raise RuntimeError(f"Cannot read Flutter test report: {error}") from error
    except (ValueError, KeyError, TypeError) as error:
        raise RuntimeError(f"Invalid Flutter test report after {completed} tests: {error}") from error
    # The Dart test runner reports null on premature shutdown. Some Flutter
    # failures produce no final event at all, even with a zero process status.
    if not completed or not last or last["type"] != "done" or last.get("success") is not True:
        raise RuntimeError(f"Flutter did not complete successfully ({completed} tests finished)")
    return completed


def flutter_test_command(flutter, *arguments, report):
    # Let the runner size the test pool for the host. Device tests select their own concurrency.
    return [flutter, "--suppress-analytics", "test", "--no-pub",
            f"--file-reporter=json:{report}", *arguments]


def run_flutter_tests(flutter, *arguments, execute=subprocess.check_call):
    """The caller owns the process deadline, working directory and output."""
    with tempfile.TemporaryDirectory(prefix="ekdys-flutter-tests-") as directory:
        report = Path(directory) / "events.jsonl"
        execute(flutter_test_command(flutter, *arguments, report=report))
        count = verify_completion(report)
        print(f"Flutter completed {count} test{'s' if count != 1 else ''}.", flush=True)


if __name__ == "__main__":
    run_flutter_tests(*sys.argv[1:])
