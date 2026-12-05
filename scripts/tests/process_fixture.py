"""Synthetic process trees and bounded process-lifecycle assertions."""
import os
import time


EXITING_FIXTURE = """
import os
from pathlib import Path
import subprocess
import sys

directory = Path(os.environ["EKDYS_PROCESS_TEST_DIR"])
# A descendant with detached stdio cannot keep communicate() waiting. Only the
# process-group owner can detect and stop it after the direct process exits.
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(600)"],
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL)
for name, pid in (("parent.pid", os.getpid()), ("child.pid", child.pid)):
    (directory / name).write_text(str(pid))
raise SystemExit(int(os.environ["EKDYS_PROCESS_TEST_EXIT_CODE"]))
"""


def read_pid(path):
    return int(path.read_text())


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError as error:
        raise AssertionError(f"cannot probe test process {pid}: {error}") from error
    return True


def wait_for(path, timeout=5):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if path.exists():
            return read_pid(path)
        time.sleep(0.01)
    raise AssertionError(f"fixture did not create {path}")


def wait_dead(pid, timeout=5):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if not alive(pid):
            return
        time.sleep(0.02)
    raise AssertionError(f"process {pid} remained alive after cleanup")
