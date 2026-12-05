"""Reject build-directory runtime dependencies in static SQLCipher releases."""
from pathlib import PurePosixPath
import shutil
import subprocess
import sys

from scripts.ekdys_tools.processes import run_process_group


def inspect_output(command):
    (output, _errors), code, outlived = run_process_group(
        command, lambda p: p.communicate(timeout=10),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if code or outlived or len(output) > 65536:
        raise ValueError("native dependency inspection failed")
    return output.decode("utf-8", errors="strict")


def macos_dependencies(output, binary):
    lines = output.splitlines()
    if not lines or lines[0] != str(binary) + ":" or len(lines) > 65:
        raise ValueError("invalid Mach-O dependency report")
    dependencies = []
    for line in lines[1:]:
        if not line.startswith("\t") or " (compatibility version " not in line:
            raise ValueError("invalid Mach-O dependency entry")
        name = line[1:].split(" (compatibility version ", 1)[0]
        path = PurePosixPath(name)
        if (not name.startswith(("/usr/lib/", "/System/Library/"))
                or ".." in path.parts or str(path) != name):
            raise ValueError("SQLCipher release requires system libraries only")
        dependencies.append(name)
    if not dependencies:
        raise ValueError("missing Mach-O dependency report")
    return dependencies


def verify(binaries, names, target):
    """The four signed executable bytes include the static database backend."""
    result = {}
    if target.endswith("-apple-darwin") and sys.platform == "darwin":
        for name in names:
            binary = (binaries / name).resolve(strict=True)
            result[name] = macos_dependencies(inspect_output(["/usr/bin/otool", "-L", str(binary)]), binary)
    elif target.endswith("-linux-musl") and sys.platform == "linux":
        readelf = shutil.which("readelf")
        if readelf is None:
            raise ValueError("readelf is required for static Linux release inspection")
        for name in names:
            binary = (binaries / name).resolve(strict=True)
            report = inspect_output([readelf, "--wide", "--program-headers", "--dynamic", str(binary)])
            if "NEEDED" in report or "INTERP" in report or "ELF file type is" not in report:
                raise ValueError("Linux SQLCipher release must have no interpreter or shared dependency")
            result[name] = []
    else:
        raise ValueError("SQLCipher release linkage is unqualified for this native target")
    return dict(layout="static-sqlcipher-system-runtime", dependencies=result)
