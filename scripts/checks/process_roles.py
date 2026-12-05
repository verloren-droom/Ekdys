"""List this user's Ekdys server and CLI processes on macOS and Linux."""
import argparse
from collections import Counter
import ctypes
import os
import subprocess
import sys


def process_rows():
    # comm contains the executable path or task name, never the argument vector.
    listing = subprocess.check_output(["ps", "-x", "-o", "pid=,ppid=,comm="], text=True)
    libproc = ctypes.CDLL("/usr/lib/libproc.dylib") if sys.platform == "darwin" else None
    for line in listing.splitlines():
        fields = line.strip().split(None, 2)
        if len(fields) != 3:
            continue
        pid, parent, executable = fields
        name = os.path.basename(executable)
        if name.partition("(")[0] not in {"ekdys-cli", "ekdys-server"}:
            continue
        if libproc is not None:
            # macOS ps can show the executable path even after the kernel name changes.
            buffer = ctypes.create_string_buffer(128)
            if libproc.proc_name(int(pid), buffer, len(buffer)) <= 0:
                continue
            name = os.fsdecode(buffer.value)
        yield int(pid), int(parent), name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    rows = sorted(process_rows())
    counts = Counter(name for _, _, name in rows)
    print(f"{'PID':>7} {'PPID':>7}  NAME")
    for pid, parent, name in rows:
        label = f"{name}({pid})" if counts[name] > 1 else name
        print(f"{pid:>7} {parent:>7}  {label}")


if __name__ == "__main__":
    main()
