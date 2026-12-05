"""Bounded product Store journeys under a disposable process's file-size limit."""
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import signal
import stat
import sys
import tempfile
import time

from scripts.ekdys_tools.check_process import CheckProcess
from scripts.ekdys_tools.validation import require


FILE_LIMIT = 64 * 1024
MAX_FILE_BYTES = 16 * 1024 * 1024
OUTPUT_LIMIT = 8192
TEST_NAME = "store::tests::file_failure::file_growth_failure_child"
MODE_ENV = "EKDYS_STORAGE_FILE_FAILURE_MODE"
DIRECTORY_ENV = "EKDYS_STORAGE_FILE_FAILURE_DIRECTORY"
PREPARED = re.compile(rb"storage_file_failure_prepared ([0-9a-f]{64}) ([0-9a-f]{64})")
RECOVERED_COPY = re.compile(rb"storage_file_failure_recovered copy ([0-9a-f]{64})")
MARKERS = (
    b"EKDYS_SYNTHETIC_FILE_FAILURE_ORIGINAL",
    b"EKDYS_SYNTHETIC_FILE_FAILURE_CANDIDATE",
    b"EKDYS_SYNTHETIC_FILE_FAILURE_RECOVERED",
    b"dev.ekdys.storage-faults",
    b"subject:synthetic-file-failure",
)

# Executed only inside the finite, independently supervised child. Ignoring
# SIGXFSZ survives exec and lets the actual write report EFBIG. Neither a
# preexec_fn nor a resource/signal change in the controller is necessary.
CHILD_LAUNCHER = f"""
import os, resource, signal, sys
resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
if sys.argv[1] == "limited":
    signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
    _, hard = resource.getrlimit(resource.RLIMIT_FSIZE)
    if hard != resource.RLIM_INFINITY and hard < {FILE_LIMIT}:
        raise SystemExit("storage_file_failure_limit_unavailable")
    resource.setrlimit(resource.RLIMIT_FSIZE, ({FILE_LIMIT}, hard))
os.execv(sys.argv[2], sys.argv[2:])
"""


def child_command(command, *, limited=False):
    """Forbid core dumps in every child; limit file growth only for faults."""
    require(bool(command), "storage_file_failure_missing_command")
    return [sys.executable, "-I", "-c", CHILD_LAUNCHER,
            "limited" if limited else "normal", *map(str, command)]


def _reject_disclosure(data, values):
    for value in values:
        if not value:
            continue
        encoded = bytearray(value.hex(), "ascii")
        uppercase = bytearray(encoded.upper())
        try:
            require(value not in data and encoded not in data and uppercase not in data,
                    "storage_file_failure_disclosed")
        finally:
            encoded[:] = bytes(len(encoded))
            uppercase[:] = bytes(len(uppercase))


def invoke_child(command, environment, frame, deadline, expected_receipt, protected=()):
    """A receipt qualifies only with bounded output, successful exit and cleanup."""
    remaining = deadline - time.monotonic()
    require(remaining > 0, "storage_file_failure_deadline")
    with CheckProcess(command, environment, timeout=min(10, remaining), budget=OUTPUT_LIMIT) as child:
        try:
            child.send(frame, eof=True)
            code = child.finish()
            require(sum(map(len, child.output.values())) <= OUTPUT_LIMIT,
                    "storage_file_failure_output_limit")
            for output in child.output.values():
                _reject_disclosure(output, protected)
            require(code == 0 and not child.output["stderr"], "storage_file_failure_child_failed")
            receipts = [line for line in child.output["stdout"].splitlines()
                        if line.startswith(b"storage_file_failure_")]
            require(len(receipts) == 1, "storage_file_failure_receipt")
            receipt = bytes(receipts[0])
            if isinstance(expected_receipt, bytes):
                valid = receipt == expected_receipt
            else:
                valid = expected_receipt.fullmatch(receipt) is not None
            require(valid, "storage_file_failure_receipt")
            observation = {
                "exit_code": code,
                "output_sha256": {name: hashlib.sha256(output).hexdigest()
                                  for name, output in child.output.items()},
            }
            return receipt, observation
        finally:
            # Rejected child output must not outlive the sole pipe owner with
            # an accidental copy of its protected input or synthetic records.
            for output in child.output.values():
                output[:] = bytes(len(output))
            child.pending[:] = bytes(len(child.pending))
            child.lines.clear()


def snapshot(directory, protected):
    """Inspect only this journey's exact private regular-file layout."""
    metadata = directory.lstat()
    require(stat.S_ISDIR(metadata.st_mode) and stat.S_IMODE(metadata.st_mode) == 0o700
            and metadata.st_uid == os.geteuid(), "storage_file_failure_directory")
    expected_directories = {"source", "target", "recovery", "keys"}
    require({path.name for path in directory.iterdir()} == expected_directories,
            "storage_file_failure_unexpected_file")
    result = {}
    for name in sorted(expected_directories):
        parent = directory / name
        metadata = parent.lstat()
        require(stat.S_ISDIR(metadata.st_mode) and stat.S_IMODE(metadata.st_mode) == 0o700
                and metadata.st_uid == os.geteuid(), "storage_file_failure_directory")
        allowed = {"source.sealed", "target.sealed", "recovery.sealed"} if name == "keys" else {
            "records.db", "records.db-wal", "records.db-shm"}
        paths = sorted(parent.iterdir())
        require({path.name for path in paths} <= allowed, "storage_file_failure_unexpected_file")
        for path in paths:
            metadata = path.lstat()
            require(stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1
                    and metadata.st_uid == os.geteuid()
                    and stat.S_IMODE(metadata.st_mode) == 0o600,
                    "storage_file_failure_file_type")
            require(metadata.st_size <= MAX_FILE_BYTES, "storage_file_failure_file_limit")
            data = path.read_bytes()
            _reject_disclosure(data, protected)
            require(not data.startswith(b"SQLite format 3\0"), "storage_file_failure_plaintext")
            result[str(path.relative_to(directory))] = {
                "sha256": hashlib.sha256(data).hexdigest(),
                "bytes": metadata.st_size,
                "device": metadata.st_dev,
                "inode": metadata.st_ino,
                "mtime_ns": metadata.st_mtime_ns,
                "mode": stat.S_IMODE(metadata.st_mode),
                "links": metadata.st_nlink,
            }
    return result


def _files_under(files, name):
    return {path: value for path, value in files.items() if path.startswith(name + "/")}


def _original_keys(files):
    return {path: files.get(path) for path in ("keys/source.sealed", "keys/target.sealed")}


def run_file_failure(binary, environment, deadline):
    """Qualify write/copy refusal and new Host recovery under one fixed budget."""
    original_limit = resource.getrlimit(resource.RLIMIT_FSIZE)
    original_core = resource.getrlimit(resource.RLIMIT_CORE)
    original_signal = signal.getsignal(signal.SIGXFSZ)
    scenarios = []
    root = bytearray(os.urandom(32))
    try:
        for operation in ("write", "copy"):
            with tempfile.TemporaryDirectory(prefix=f"ekdys-file-failure-{operation}-") as temporary:
                directory = Path(temporary)
                directory.chmod(0o700)
                for name in ("source", "target", "recovery", "keys"):
                    (directory / name).mkdir(mode=0o700)
                command = [str(binary), "--ignored", "--exact", TEST_NAME,
                           "--nocapture", "--test-threads=1"]
                protected = (root, *MARKERS)
                observations = []

                def invoke(stage, source_hash=bytes(32), target_hash=bytes(32)):
                    mode = f"{stage}-{operation}"
                    frame = bytearray(root)
                    try:
                        frame.extend(source_hash)
                        frame.extend(target_hash)
                        child_environment = {**environment, MODE_ENV: mode, DIRECTORY_ENV: str(directory)}
                        if stage == "prepare":
                            expected = PREPARED
                        elif stage == "fail":
                            expected = f"storage_file_failure_observed {operation} storage_commit_unknown".encode()
                        elif operation == "copy":
                            expected = RECOVERED_COPY
                        else:
                            expected = b"storage_file_failure_recovered write"
                        receipt, observation = invoke_child(
                            child_command(command, limited=stage == "fail"),
                            child_environment, memoryview(frame), deadline, expected, protected)
                        observations.append({"mode": mode, **observation})
                        return receipt
                    finally:
                        frame[:] = bytes(len(frame))

                prepared = invoke("prepare")
                match = PREPARED.fullmatch(prepared)
                require(match is not None, "storage_file_failure_receipt")
                source_hash, target_hash = (bytes.fromhex(group.decode("ascii")) for group in match.groups())
                before = snapshot(directory, protected)
                for name, expected in (("source", source_hash), ("target", target_hash)):
                    key = before.get(f"keys/{name}.sealed")
                    require(key is not None and key["bytes"] == 88 and key["sha256"] == expected.hex(),
                            "storage_file_failure_sealed_key")
                require("source/records.db" in before and not _files_under(before, "target")
                        and not _files_under(before, "recovery")
                        and set(_files_under(before, "keys")) == {"keys/source.sealed", "keys/target.sealed"},
                        "storage_file_failure_prepare")
                if operation == "write":
                    require(all(value["bytes"] < FILE_LIMIT for value in _files_under(before, "source").values()),
                            "storage_file_failure_prepare")
                invoke("fail", source_hash, target_hash)
                failed = snapshot(directory, protected)
                require(_files_under(failed, "keys") == _files_under(before, "keys"),
                        "storage_file_failure_key_changed")
                if operation == "copy":
                    require("target/records.db" in failed, "storage_file_failure_target_missing")
                else:
                    require(not _files_under(failed, "target"), "storage_file_failure_unexpected_target")
                receipt = invoke("recover", source_hash, target_hash)
                recovered = snapshot(directory, protected)
                require(_original_keys(recovered) == _original_keys(before),
                        "storage_file_failure_key_changed")
                if operation == "copy":
                    match = RECOVERED_COPY.fullmatch(receipt)
                    require(match is not None, "storage_file_failure_receipt")
                    expected = match.group(1).decode("ascii")
                    recovery_key = recovered.get("keys/recovery.sealed")
                    require(recovery_key is not None and recovery_key["bytes"] == 88
                            and recovery_key["sha256"] == expected
                            and expected not in {source_hash.hex(), target_hash.hex()},
                            "storage_file_failure_sealed_key")
                else:
                    require("keys/recovery.sealed" not in recovered,
                            "storage_file_failure_unexpected_file")
                require(_files_under(recovered, "target") == _files_under(failed, "target"),
                        "storage_file_failure_target_changed")
                require("source/records.db" in recovered, "storage_file_failure_recovery_missing")
                if operation == "copy":
                    require("recovery/records.db" in recovered, "storage_file_failure_recovery_missing")
                scenarios.append({"operation": operation, "processes": observations,
                                  "files_sha256": {path: value["sha256"] for path, value in recovered.items()},
                                  "failed_target_preserved": operation == "copy"})
        result = {"passed": True, "file_limit_bytes": FILE_LIMIT, "scenarios": scenarios,
                  "scope": "isolated-process RLIMIT_FSIZE with SIGXFSZ ignored; product write/copy commit failure "
                           "and fresh Host recovery; no disk exhaustion, power loss, sync failure or NAS qualification"}
        _reject_disclosure(json.dumps(result, sort_keys=True).encode(), (root, *MARKERS))
        return result
    finally:
        root[:] = bytes(len(root))
        require(resource.getrlimit(resource.RLIMIT_FSIZE) == original_limit
                and resource.getrlimit(resource.RLIMIT_CORE) == original_core
                and signal.getsignal(signal.SIGXFSZ) == original_signal,
                "storage_file_failure_parent_changed")
