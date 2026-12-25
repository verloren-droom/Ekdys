#!/usr/bin/env python3
"""Validate the explicit SQLCipher product adapter using a supplied native prefix."""
import argparse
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

from scripts import ROOT
from scripts.ekdys_tools.check_process import CheckProcess
from scripts.ekdys_tools.processes import exit_on_signal
from scripts.ekdys_tools.rust_toolchain import cargo_executable
from scripts.ekdys_tools.sqlcipher import digest, storage_environment
from scripts.ekdys_tools.validation import require
from scripts.ekdys_tools.storage_file_failure import run_file_failure


ACCEPTANCE_SECONDS = 270


def key_handoff(binary, environment, deadline):
    """Retain only ciphertext between finite, independently authorized owners."""
    root = bytearray(os.urandom(32))
    observations = []
    try:
        with tempfile.TemporaryDirectory(prefix="ekdys-key-handoff-") as temporary:
            directory = Path(temporary)
            directory.chmod(0o700)
            for name in ("material", "database"):
                (directory / name).mkdir(mode=0o700)

            def invoke(mode, expected_hash, supplied_root=None):
                frame = bytearray(root if supplied_root is None else supplied_root)
                try:
                    frame.extend(expected_hash)
                    frame.extend((1).to_bytes(8, "big"))
                    remaining = deadline - time.monotonic()
                    require(remaining > 0, "product_storage_check_deadline")
                    child_environment = dict(environment, EKDYS_KEY_HANDOFF_MODE=mode,
                                             EKDYS_KEY_HANDOFF_DIRECTORY=str(directory))
                    command = [str(binary), "--ignored", "--exact", "protected_key_handoff_child",
                               "--nocapture", "--test-threads=1"]
                    with CheckProcess(command, child_environment, timeout=remaining, budget=8192) as child:
                        child.send(memoryview(frame), eof=True)
                        code = child.finish()
                        output = bytes(child.output["stdout"])
                        require(code == 0 and not child.output["stderr"], "storage_key_handoff_failed")
                        require(root not in output and root.hex().encode() not in output,
                                "storage_key_handoff_disclosed")
                        observations.append({"mode": mode, "exit_code": code,
                                             "output_sha256": hashlib.sha256(output).hexdigest()})
                        return output
                finally:
                    frame[:] = bytes(len(frame))

            def snapshot():
                result = {}
                require({path.name for path in directory.iterdir()} == {"material", "database"},
                        "storage_key_handoff_unexpected_file")
                for name, allowed in (
                    ("material", {"key.sealed"}),
                    ("database", {"records.db", "records.db-wal", "records.db-shm", "records.db-journal"}),
                ):
                    parent = directory / name
                    metadata = parent.lstat()
                    require(stat.S_ISDIR(metadata.st_mode) and stat.S_IMODE(metadata.st_mode) == 0o700
                            and metadata.st_uid == os.geteuid(), "storage_key_handoff_directory")
                    paths = list(parent.iterdir())
                    require({path.name for path in paths} <= allowed,
                            "storage_key_handoff_unexpected_file")
                    for path in sorted(paths):
                        metadata = path.lstat()
                        require(stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1
                                and metadata.st_uid == os.geteuid()
                                and stat.S_IMODE(metadata.st_mode) == 0o600,
                                "storage_key_handoff_file_type")
                        require(metadata.st_size <= 16 * 1024 * 1024,
                                "storage_key_handoff_file_limit")
                        data = path.read_bytes()
                        require(all(value not in data for value in (
                            root, root.hex().encode(), b"EKDYS_SEALED_KEY_PROCESS_ORIGINAL",
                            b"EKDYS_SEALED_KEY_PROCESS_UPDATED", b"dev.ekdys.key-handoff",
                            b"subject:handoff")), "storage_key_handoff_plaintext")
                        require(not data.startswith(b"SQLite format 3\0"), "storage_key_handoff_plaintext")
                        result[str(path.relative_to(directory))] = digest(path)
                return result

            prepared = invoke("prepare", bytes(32))
            hashes = re.findall(rb"storage_key_material_hash=([0-9a-f]{64})\n", prepared)
            require(len(hashes) == 1, "storage_key_handoff_hash")
            expected_hash = bytes.fromhex(hashes[0].decode("ascii"))
            material = directory / "material/key.sealed"
            require(material.stat().st_size == 88 and digest(material) == expected_hash.hex(),
                    "storage_key_handoff_material")
            snapshot()
            require(invoke("create", expected_hash).count(b"storage_key_handoff_created\n") == 1,
                    "storage_key_handoff_stage")
            original = snapshot()
            wrong_root = bytearray(root)
            wrong_root[0] ^= 1
            try:
                require(invoke("reject-root", expected_hash, wrong_root)
                        .count(b"storage_key_handoff_refused\n") == 1, "storage_key_handoff_stage")
            finally:
                wrong_root[:] = bytes(len(wrong_root))
            wrong_hash = bytearray(expected_hash)
            wrong_hash[0] ^= 1
            require(invoke("reject-hash", wrong_hash).count(b"storage_key_handoff_refused\n") == 1,
                    "storage_key_handoff_stage")
            require(snapshot() == original, "storage_key_handoff_refusal_mutated_files")
            for mode in ("restore", "confirm"):
                require(invoke(mode, expected_hash).count(b"storage_key_handoff_restored\n") == 1,
                        "storage_key_handoff_stage")
            final = snapshot()
            require(final["material/key.sealed"] == expected_hash.hex(),
                    "storage_key_handoff_material_changed")
            return {"passed": True, "processes": observations, "files_sha256": final,
                    "scope": "anonymous-pipe synthetic root; fresh create, reject, restore and confirm owners; "
                             "no public raw DEK, product custodian or independent freshness service"}
    finally:
        root[:] = bytes(len(root))


def acceptance_commands(environment, target):
    """Single source for the original eight acceptance stages and their compilation."""
    common = ["-p", "ekdys-storage", "--features", "sqlcipher", "--locked", "--offline",
              "--target-dir", str(target)]
    server = ["-p", "ekdys-server", "--features", "sqlcipher", "--locked", "--offline",
             "--target-dir", str(target)]
    return [
        [environment["CARGO"], "clippy", *common, "--all-targets", "--", "-D", "warnings"],
        [environment["CARGO"], "test", *common, "--lib", "--test", "records", "--test", "copy", "--test", "handoff", "--message-format=json", "--",
         "--test-threads=1", "--nocapture"],
        [environment["CARGO"], "test", *common, "--test", "key_handoff", "--no-run",
         "--message-format=json"],
        [environment["CARGO"], "build", "-p", "ekdys-worker", "--locked", "--offline",
         "--target-dir", str(target), "--message-format=json"],
        [environment["CARGO"], "clippy", *server, "--all-targets", "--", "-D", "warnings"],
        # Library fixtures use independent state and listeners.
        [environment["CARGO"], "test", *server, "--lib", "--message-format=json", "--",
         "--test-threads=2", "--nocapture", "--format=terse"],
        [environment["CARGO"], "test", *server, "--bin", "ekdys-server", "--message-format=json", "--",
         "--test-threads=1"],
        # Each startup fixture launches its own process tree. Avoid competing
        # with another fixture inside the real worker's execution deadline.
        [environment["CARGO"], "test", *server, "--test", "startup", "--message-format=json", "--",
         "--test-threads=1", "--nocapture"],
    ]


def preparation_command(command):
    """Keep Cargo selections/features/profile identical; never execute test harnesses."""
    prepared = list(command)
    if prepared[1] == "test":
        if "--" in prepared:
            prepared = prepared[:prepared.index("--")]
        if "--no-run" not in prepared:
            prepared.append("--no-run")
    return prepared


def storage_worker(exported, target):
    """Bind execution to this build without starting a worker during preparation."""
    expected = digest(exported)
    selected = exported
    if sys.platform == "darwin":
        # Cargo can replace even a fresh export with a new file on macOS.
        # Keep the same executable across stages, including concurrent prepares.
        selected = target / "acceptance-workers" / expected / "ekdys-worker"
        selected.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        try:
            selected.hardlink_to(exported)
        except FileExistsError:
            pass
        require(digest(selected) == expected, "product_storage_worker_changed")
    require(os.access(selected, os.X_OK), "product_storage_worker_not_executable")
    return selected, expected


def run_stage(command, environment, timeout, stage, purpose):
    started = time.monotonic()
    outcome = "failed"
    print(json.dumps({"native_stage": stage, "purpose": purpose, "state": "started",
                      "budget_seconds": round(timeout, 3)}), file=sys.stderr, flush=True)
    try:
        with CheckProcess(command, environment, timeout=timeout, budget=131072, stages=False) as child:
            try:
                code = child.finish()
            finally:
                # Preserve bounded compiler/test diagnostics even on timeout.
                for name, output in child.output.items():
                    stream = sys.stdout.buffer if name == "stdout" else sys.stderr.buffer
                    stream.write(output)
                    stream.flush()
            output = child.output
        # Successful process exit does not conceal descendant cleanup failure.
        outcome = "passed" if code == 0 else "failed"
        return code, output, round(time.monotonic() - started, 3)
    finally:
        print(json.dumps({"native_stage": stage, "purpose": purpose, "state": outcome,
                          "seconds": round(time.monotonic() - started, 3)}),
              file=sys.stderr, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    native_input = parser.add_mutually_exclusive_group(required=True)
    native_input.add_argument("--sqlcipher-prefix", type=Path,
                              help="explicit prefix of the independently prepared SQLCipher native build")
    native_input.add_argument("--sqlcipher-receipt", type=Path,
                              help="verify a trusted scripts.build.sqlcipher receipt and use its prefix")
    parser.add_argument("--prepare-only", action="store_true",
                        help="compile the exact acceptance artifacts without running tests; not acceptance")
    arguments = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    signal.signal(signal.SIGTERM, exit_on_signal)
    prefix = arguments.sqlcipher_prefix
    expected_native = None
    if arguments.sqlcipher_receipt is not None:
        from scripts.build.sqlcipher import load_receipt
        prefix, expected_native = load_receipt(arguments.sqlcipher_receipt)
    environment, native = storage_environment(prefix)
    require(expected_native is None or native == expected_native, "product_storage_native_changed")
    environment.update(CARGO_BUILD_JOBS="2", CARGO_INCREMENTAL="0")
    target = ROOT / "target/product-storage"
    commands = acceptance_commands(environment, target)
    worker_sha256 = None
    if arguments.prepare_only:
        records = []
        for stage, command in enumerate(commands, 1):
            prepared = preparation_command(command)
            code, output, seconds = run_stage(prepared, environment, 600, stage, "compile")
            require(code == 0, "product_storage_compile_failed")
            if "ekdys-worker" in command:
                path = cargo_executable(output["stdout"].decode(), "ekdys-worker", test=False)
                _, worker_sha256 = storage_worker(Path(path), target)
            records.append({"command": prepared, "exit_code": code, "seconds": seconds,
                            "output_sha256": {name: hashlib.sha256(value).hexdigest()
                                              for name, value in output.items()}})
        print(json.dumps({"prepared": True, "accepted": False, "native": native, "worker_sha256": worker_sha256,
                          "stages": records}, sort_keys=True))
        return
    started = time.monotonic()
    records = []
    test_binaries = {}
    process_crash = None
    for stage, command in enumerate(commands, 1):
        remaining = ACCEPTANCE_SECONDS - (time.monotonic() - started)
        require(remaining > 0, "product_storage_check_deadline")
        code, output, seconds = run_stage(command, environment, remaining, stage, "accept")
        records.append({"command": command, "exit_code": code, "seconds": seconds,
                        "output_sha256": {name: hashlib.sha256(value).hexdigest()
                                          for name, value in output.items()}})
        require(code == 0, "product_storage_check_failed")
        if "ekdys-storage" in command and "--lib" in command:
            receipt = (
                b"storage_crash_summary phases=4 sigkill=4 write_uncommitted=1 "
                b"write_committed=1 copy_uncommitted=1 copy_committed=1 recovered=4"
            )
            require(bytes(output["stdout"]).splitlines().count(receipt) == 1,
                    "storage_process_crash_receipt")
            require(process_crash is None, "storage_process_crash_duplicate")
            process_crash = {"passed": True, "phases": 4, "sigkill": 4, "recovered": 4,
                             "scope": "product Store barriers before and after write/copy COMMIT; "
                                      "no power-loss or arbitrary mid-I/O qualification"}
        if "--message-format=json" in command:
            artifacts = [json.loads(line) for line in output["stdout"].splitlines()
                         if line.startswith(b"{")]
            for item in artifacts:
                if item.get("reason") != "compiler-artifact" or not item.get("executable"):
                    continue
                target_info = item.get("target", {})
                name = target_info.get("name")
                if name in {"ekdys_server", "ekdys-server"}:
                    name = "ekdys_server_" + (
                        target_info["kind"][0] if item["profile"]["test"] else "service")
                elif name == "startup":
                    name = "ekdys_server_startup"
                elif name == "ekdys-worker":
                    name = "ekdys_worker"
                elif name == "ekdys-key-provider":
                    name = "ekdys_key_provider"
                require(name in {"ekdys_storage", "records", "copy", "handoff", "key_handoff",
                                 "ekdys_server_lib", "ekdys_server_bin",
                                 "ekdys_server_startup", "ekdys_server_service",
                                 "ekdys_worker", "ekdys_key_provider"}
                        and name not in test_binaries, "product_storage_test_executable")
                binary = Path(item["executable"])
                if name == "ekdys_worker":
                    binary, worker_sha256 = storage_worker(binary, target)
                    environment["EKDYS_STORAGE_TEST_WORKER"] = str(binary)
                test_binaries[name] = binary
    require(set(test_binaries) == {"ekdys_storage", "records", "copy", "handoff", "key_handoff",
                                   "ekdys_server_lib", "ekdys_server_bin",
                                   "ekdys_server_startup", "ekdys_server_service",
                                   "ekdys_worker", "ekdys_key_provider"},
            "product_storage_test_executable")
    handoff_binary = test_binaries["key_handoff"]
    handoff = key_handoff(handoff_binary, environment, started + ACCEPTANCE_SECONDS)
    file_failure = run_file_failure(test_binaries["ekdys_storage"], environment, started + ACCEPTANCE_SECONDS)
    require(process_crash is not None, "storage_process_crash_missing")
    require(time.monotonic() - started <= ACCEPTANCE_SECONDS, "product_storage_check_deadline")
    sources = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "apps/ekdys-server/Cargo.toml",
               *(ROOT / "apps/ekdys-server/src").rglob("*.rs"),
               ROOT / "apps/ekdys-cli/Cargo.toml", *(ROOT / "apps/ekdys-cli/src").rglob("*.rs"),
               ROOT / "apps/ekdys-worker/Cargo.toml", ROOT / "apps/ekdys-worker/build.rs",
               *(ROOT / "apps/ekdys-worker/src").rglob("*.rs"),
               *(ROOT / "apps/ekdys-worker/macos").glob("*"),
               ROOT / "tests/support/process.rs",
               ROOT / "tests/support/peer_pki.rs", ROOT / "tests/fixtures/tls/openssl.cnf",
               *(ROOT / "apps/ekdys-server/tests").rglob("*.rs"),
               *(ROOT / "tests/fixtures/plugins/storage-js").glob("*"),
               *(ROOT / "crates").rglob("*.rs"), *(ROOT / "crates").glob("*/Cargo.toml"),
               Path(__file__), ROOT / "scripts/__init__.py", ROOT / "scripts/ekdys_tools/__init__.py",
               ROOT / "scripts/ekdys_tools/check_process.py",
               ROOT / "scripts/ekdys_tools/sqlcipher.py",
               ROOT / "scripts/ekdys_tools/storage_file_failure.py",
               ROOT / "scripts/ekdys_tools/processes.py",
               ROOT / "scripts/ekdys_tools/rust_toolchain.py",
               ROOT / "scripts/ekdys_tools/validation.py"]
    hashes = {str(path.relative_to(ROOT)): digest(path) for path in test_binaries.values()}
    require(hashes[str(test_binaries["ekdys_worker"].relative_to(ROOT))] == worker_sha256,
            "product_storage_worker_changed")
    print(json.dumps({"passed": True, "native": native, "stages": records,
                      "sources_sha256": {str(path.relative_to(ROOT)): digest(path) for path in sources},
                      "key_handoff": handoff,
                      "process_crash": process_crash,
                      "file_write_failure": file_failure,
                      "test_binaries_sha256": hashes,
                      "seconds": round(time.monotonic() - started, 3),
                      "budget_seconds": ACCEPTANCE_SECONDS,
                      "scope": "explicit SQLCipher feature, synthetic bounded records and original Engine Host; "
                               "product reference preparation/confirmation and actual controlled service initialization, transaction cleanup, complete encrypted copy, terminal source handoff "
                               "and protected startup storage selection and independent recovery with anonymous-pipe resupply; "
                               "authenticated WSS plugin-selected text records and immutable event publications through the real worker and original Store; "
                               "not external key custody, generic subject ACL, raw database APIs or full product acceptance"},
                     sort_keys=True))


if __name__ == "__main__":
    main()
