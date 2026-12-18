"""Keep the Dart analyzer and its server in one owned Linux process group."""
import ctypes
import os
import subprocess
import sys


def main(command):
    # The CLI can exit before its analysis server. Adopt and join only this
    # command's descendants. The outer runner still owns the timeout and group.
    libc = ctypes.CDLL(None, use_errno=True)
    pr_set_child_subreaper = 36  # linux/prctl.h
    if libc.prctl(pr_set_child_subreaper, 1, 0, 0, 0) != 0:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))
    status = subprocess.call(command)
    while True:
        try:
            _, child = os.wait()
        except ChildProcessError:
            return status
        status = status or os.waitstatus_to_exitcode(child)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
