"""Launch a Linux Cargo test binary with only the standard descriptors."""
import subprocess
import sys


if __name__ == "__main__":
    if sys.platform != "linux" or len(sys.argv) < 2:
        raise SystemExit("Pass a Linux Cargo test executable and its arguments.")
    code = subprocess.call(sys.argv[1:], close_fds=True)
    sys.exit(128 - code if code < 0 else code)
