#!/usr/bin/env python3
"""Package an existing trusted worker as a local macOS App Sandbox bundle."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import selectors
import stat
import subprocess
import sys
import time

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.processes import run_process_group


ASSETS = ROOT / "apps/ekdys-worker/macos"
IDENTIFIER = "com.ekdys.worker"
ENTITLEMENTS = {"com.apple.security.app-sandbox": True}
MAX_EXECUTABLE_BYTES = 64 * 1024 * 1024


def require(condition, code):
    if not condition:
        raise RuntimeError(code)


def codesign(arguments):
    """Own one fixed system tool, bounded pipes and its finite process group."""
    output = {"stdout": bytearray(), "stderr": bytearray()}
    deadline = time.monotonic() + 10

    def collect(process):
        with selectors.DefaultSelector() as selector:
            for name in output:
                stream = getattr(process, name)
                os.set_blocking(stream.fileno(), False)
                selector.register(stream, selectors.EVENT_READ, name)
            while selector.get_map():
                remaining = deadline - time.monotonic()
                require(remaining > 0, "worker_signing_deadline")
                for key, _ in selector.select(min(remaining, 0.1)):
                    chunk = os.read(key.fileobj.fileno(), 4096)
                    if chunk:
                        output[key.data].extend(chunk)
                        require(sum(map(len, output.values())) <= 16384, "worker_signing_output_limit")
                    else:
                        selector.unregister(key.fileobj)
            remaining = deadline - time.monotonic()
            require(remaining > 0, "worker_signing_deadline")
            return process.wait(timeout=remaining)

    _, code, outlived = run_process_group(
        ["/usr/bin/codesign", *map(str, arguments)], collect, cwd="/",
        env={"PATH": "/usr/bin:/bin"}, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    require(not outlived and code == 0, "worker_signing_failed")
    return output


def package(worker, output):
    require(sys.platform == "darwin", "worker_packaging_unsupported")
    require(output.suffix == ".app", "worker_bundle_path_invalid")
    # Resolve the existing parent before creation; deployment protects it. An
    # existing candidate (including a symlink) is never overwritten or removed.
    output = output.parent.resolve(strict=True) / output.name
    info = (ASSETS / "Info.plist").read_bytes()
    entitlements = (ASSETS / "worker.entitlements").read_bytes()
    require(plistlib.loads(info)["CFBundleIdentifier"] == IDENTIFIER
            and plistlib.loads(entitlements) == ENTITLEMENTS, "worker_bundle_assets_invalid")
    descriptor = os.open(worker, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as source:
        metadata = os.fstat(source.fileno())
        require(stat.S_ISREG(metadata.st_mode) and metadata.st_mode & 0o111
                and 0 < metadata.st_size <= MAX_EXECUTABLE_BYTES, "worker_executable_invalid")
        output.mkdir(mode=0o700)
        contents = output / "Contents"
        (contents / "MacOS").mkdir(parents=True, mode=0o700)
        (contents / "Resources").mkdir(mode=0o700)
        executable = contents / "MacOS/ekdys-worker"
        digest = hashlib.sha256()
        copied = 0
        with executable.open("xb") as target:
            while chunk := source.read(1024 * 1024):
                copied += len(chunk)
                require(copied <= metadata.st_size, "worker_executable_changed")
                target.write(chunk)
                digest.update(chunk)
        require(copied == metadata.st_size, "worker_executable_changed")
    executable.chmod(0o700)
    (contents / "Info.plist").write_bytes(info)
    receipt = {"format": 1, "identifier": IDENTIFIER, "source_sha256": digest.hexdigest(),
               "source_bytes": copied, "entitlements": ENTITLEMENTS,
               "qualification": "local ad-hoc first-party artifact; target OS behavior requires separate verification"}
    (contents / "Resources/worker.json").write_text(json.dumps(receipt, sort_keys=True) + "\n")
    codesign(["--force", "--sign", "-", "--timestamp=none", "--options", "runtime",
              "--identifier", IDENTIFIER, "--entitlements", ASSETS / "worker.entitlements", output])
    codesign(["--verify", "--strict", output])
    observed = codesign(["--display", "--entitlements", "-", "--xml", output])
    require(plistlib.loads(observed["stdout"]) == ENTITLEMENTS, "worker_entitlements_mismatch")
    details = codesign(["--display", "--verbose=4", output])["stderr"].decode("utf-8", "strict")
    flags = re.search(r"^CodeDirectory .* flags=0x([0-9a-fA-F]+)\(", details, re.MULTILINE)
    require("Identifier=" + IDENTIFIER + "\n" in details and flags is not None
            and int(flags[1], 16) == 0x10002
            and "Signature=adhoc\n" in details, "worker_signature_mismatch")
    return {**receipt, "bundle": str(output), "executable": str(executable),
            "signed_sha256": file_sha256(executable),
            "strict_signature_verified": True, "worker_executed": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True, help="existing trusted worker executable")
    parser.add_argument("--output", type=Path, required=True, help="new .app directory; never overwritten")
    args = parser.parse_args()
    try:
        print(json.dumps(package(args.worker, args.output), sort_keys=True))
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
