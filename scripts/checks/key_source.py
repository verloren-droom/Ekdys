#!/usr/bin/env python3
"""Check one native macOS key source with synthetic SQLCipher records."""
import argparse
from contextlib import ExitStack
import hmac
import json
import os
from pathlib import Path
import resource
import selectors
import signal
import subprocess
import sys
import tempfile
import time

from scripts import ROOT
from scripts.checks.sqlcipher import (
    MAX_REPORT_BYTES, check_encrypted_files, create_closed, invoke, prepare_storage, snapshot,
)
from scripts.ekdys_tools.sqlcipher import digest
from scripts.ekdys_tools.validation import require
from scripts.ekdys_tools.processes import cleanup_process_group, exit_on_signal


HELPER_ERRORS = frozenset({
    "keychain_invalid_arguments", "keychain_invalid_input", "keychain_input_failed",
    "keychain_output_failed", "keychain_input_pipe_required", "keychain_output_pipe_required",
    "keychain_duplicate", "keychain_missing", "keychain_signing_required",
    "keychain_interaction_required", "keychain_authentication_failed",
    "keychain_authentication_cancelled", "keychain_unavailable", "keychain_invalid_configuration",
    "keychain_invalid_material", "keychain_protection_mismatch", "keychain_operation_failed",
})


def run_helper(binary, environment, mode, account, material=b"", timeout=10):
    """Own bounded binary pipes. Only a successful fetch transfers its buffer."""
    process = subprocess.Popen([str(binary), mode, account], cwd=ROOT, env=environment,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, bufsize=0, start_new_session=True)
    output = {"stdout": bytearray(), "stderr": bytearray()}
    transferred = False
    descendants = True
    selector = None
    deadline = time.monotonic() + timeout
    try:
        selector = selectors.DefaultSelector()
        for name in output:
            pipe = getattr(process, name)
            os.set_blocking(pipe.fileno(), False)
            selector.register(pipe, selectors.EVENT_READ, name)
        require(len(material) <= 49, "key_source_input_limit")
        if material:
            require(process.stdin.write(material) == len(material), "key_source_short_write")
        process.stdin.close()
        while selector.get_map():
            remaining = deadline - time.monotonic()
            require(remaining > 0, "key_source_deadline")
            for event, _ in selector.select(min(remaining, 0.1)):
                chunk = os.read(event.fileobj.fileno(), 128)
                if not chunk:
                    selector.unregister(event.fileobj)
                    continue
                name = event.data
                limit = 48 if name == "stdout" else 128
                require(len(output[name]) + len(chunk) <= limit, "key_source_output_limit")
                output[name].extend(chunk)
        remaining = deadline - time.monotonic()
        require(remaining > 0, "key_source_deadline")
        try:
            code = process.wait(timeout=remaining)
        except subprocess.TimeoutExpired:
            raise RuntimeError("key_source_deadline") from None
        observation = {"pid": process.pid}
        if code == 1 and not output["stdout"]:
            error = next((name for name in HELPER_ERRORS
                          if output["stderr"] == (name + "\n").encode()), None)
            require(error is not None, "key_source_invalid_helper_error")
            return None, {**observation, "rejected": error}
        require(code == 0 and not output["stderr"], "key_source_helper_failed")
        if mode == "fetch":
            require(len(output["stdout"]) == 48, "key_source_invalid_material")
            transferred = True
            return output["stdout"], {**observation, "stage": "fetched"}
        expected = {"provision": "provisioned", "remove": "removed"}[mode]
        require(output["stdout"] == ('{"stage":"' + expected + '"}\n').encode(),
                "key_source_invalid_stage")
        return None, {**observation, "stage": expected}
    finally:
        cleanup_complete = False
        try:
            try:
                descendants = cleanup_process_group(process)
            finally:
                with ExitStack() as closing:
                    for pipe in (process.stdin, process.stdout, process.stderr):
                        closing.callback(pipe.close)
                    if selector is not None:
                        closing.callback(selector.close)
            require(not descendants, "key_source_live_descendants")
            cleanup_complete = True
        finally:
            for name, data in output.items():
                if name != "stdout" or not transferred or not cleanup_complete:
                    data[:] = b"\0" * len(data)


def expect(observation, error=None):
    if error is not None:
        require(observation.get("rejected") == error, "key_source_wrong_rejection")
    elif "rejected" in observation:
        raise RuntimeError(observation["rejected"])


def expect_helper_rejection(binary, environment, mode, account, error):
    material, observation = run_helper(binary, environment, mode, account)
    try:
        expect(observation, error)
        return observation
    finally:
        if material is not None:
            material[:] = b"\0" * len(material)


def finish_report(report, materials):
    """Never emit a report rejected by its secret check, even on failure."""
    try:
        encoded = json.dumps(report, sort_keys=True).encode()
        safe = all(value not in encoded and bytes(value).hex().encode() not in encoded
                   for value in materials if value)
    finally:
        for value in materials:
            value[:] = b"\0" * len(value)
    if not safe:
        report.clear()
        report.update(passed=False, error="key_source_secret_in_report")
        raise RuntimeError("key_source_secret_in_report")


def journey(helper, binary, environment, report):
    material, replacement = bytearray(), bytearray()
    cleanup_pending = False
    directory = None
    observations = report["journey"] = {}
    try:
        material.extend(os.urandom(48))
        replacement.extend(os.urandom(48))
        account, other_account = os.urandom(16).hex(), os.urandom(16).hex()
        require(account != other_account and material != replacement, "key_source_random_collision")
        with tempfile.TemporaryDirectory(prefix="ekdys-key-source-") as temporary:
            directory = Path(temporary).resolve(strict=True)
            observations["initial_missing"] = expect_helper_rejection(
                helper, environment, "fetch", account, "keychain_missing")
            # The account is private to this finite attempt. Duplicate never
            # grants cleanup ownership; output/timeout uncertainty still does.
            cleanup_pending = True
            report["provision_result"] = "unconfirmed"
            _, observations["provision"] = run_helper(
                helper, environment, "provision", account, memoryview(material))
            rejection = observations["provision"].get("rejected")
            if rejection and rejection != "keychain_output_failed":
                cleanup_pending = False
                report["provision_result"] = "denied"
            expect(observations["provision"])
            report["provision_result"] = "created"

            _, observations["duplicate"] = run_helper(
                helper, environment, "provision", account, memoryview(replacement))
            expect(observations["duplicate"], "keychain_duplicate")
            for name, mode in (("wrong_account_read", "fetch"), ("wrong_account_delete", "remove")):
                observations[name] = expect_helper_rejection(
                    helper, environment, mode, other_account, "keychain_missing")

            def fetch(label):
                fetched, observation = run_helper(helper, environment, "fetch", account)
                observations[label] = observation
                expect(observation)
                if not hmac.compare_digest(fetched, material):
                    fetched[:] = b"\0" * len(fetched)
                    raise RuntimeError("key_source_material_changed")
                return fetched

            fetched = fetch("fresh_create_source")
            try:
                observations["create"], _ = create_closed(
                    binary, environment, directory, memoryview(fetched)[:32],
                    memoryview(fetched)[32:], (memoryview(fetched)[32:],))
            finally:
                fetched[:] = b"\0" * len(fetched)
            fetched = fetch("fresh_authorized_source")
            try:
                observations["authorized"] = invoke(
                    binary, environment, "authorized", directory / "record.db",
                    memoryview(fetched)[:32], memoryview(fetched)[32:],
                    expected="authorized_verified")
            finally:
                fetched[:] = b"\0" * len(fetched)
            committed = snapshot(directory)
            check_encrypted_files(directory, committed, memoryview(material)[:32],
                                  (memoryview(material)[32:],))
            _, observations["remove"] = run_helper(helper, environment, "remove", account)
            expect(observations["remove"])
            cleanup_pending = False
            observations["missing_after_remove"] = expect_helper_rejection(
                helper, environment, "fetch", account, "keychain_missing")
            require(snapshot(directory) == committed, "key_source_missing_changed_database")
            pids = [observations[name]["pid"] for name in
                    ("provision", "fresh_create_source", "fresh_authorized_source", "missing_after_remove")]
            require(len(set(pids)) == len(pids), "key_source_reused_process")
            report["closed_files"] = committed
            report["item_removed"] = True
        report["passed"] = True
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        report["operation_error"] = str(error) if isinstance(error, RuntimeError) else "key_source_io_failed"
        raise
    finally:
        try:
            if cleanup_pending:
                try:
                    _, cleanup = run_helper(helper, environment, "remove", account)
                    observations["cleanup"] = cleanup
                    require(cleanup.get("stage") == "removed" or
                            cleanup.get("rejected") == "keychain_missing", "key_source_cleanup_failed")
                    report["item_cleanup_observation"] = cleanup.get("stage", cleanup.get("rejected"))
                    # A timeout does not cancel an outstanding system request.
                    # Preserve uncertainty even if cleanup observed no item.
                    report["item_removed"] = (True if report.get("provision_result") == "created"
                                              else None)
                except (OSError, RuntimeError, subprocess.SubprocessError) as error:
                    report["cleanup_error"] = (str(error) if isinstance(error, RuntimeError)
                                               else "key_source_cleanup_io_failed")
                    raise RuntimeError("key_source_cleanup_failed") from None
        finally:
            report["temporary_materials_removed"] = directory is not None and not directory.exists()
            finish_report(report, (material[:32], material[32:], material, replacement))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", required=True, type=Path,
                        help="explicit trusted native helper; signing/profile is owned by the operator")
    parser.add_argument("--sqlcipher-prefix", required=True, type=Path)
    arguments = parser.parse_args()
    require(sys.platform == "darwin", "key_source_macos_required")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    helper = arguments.helper.resolve(strict=True)
    helper_hash = digest(helper)
    binary, environment, storage = prepare_storage(arguments.sqlcipher_prefix)
    report = {"passed": False, "candidate": "macOS Data Protection Keychain",
              "scope": "logged-in macOS operator, native key supply to new SQLCipher processes; "
                       "no lost-key recovery, durable authorization, lock-screen or daemon qualification",
              "artifacts": {"helper": helper_hash,
                            "helper_source": digest(ROOT / "tools/keychain-check/main.swift"),
                            "controller": digest(Path(__file__)), "storage": storage["artifacts"]},
              "item_removed": None, "temporary_materials_removed": False}
    code = 1
    try:
        journey(helper, binary, environment, report)
        code = 0
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        report["passed"] = False
        report["error"] = str(error) if isinstance(error, RuntimeError) else "key_source_io_failed"
        report["qualification"] = "blocked" if report["error"] in {
            "keychain_signing_required", "keychain_unavailable", "keychain_interaction_required",
            "keychain_authentication_failed", "keychain_authentication_cancelled"} else "failed"
    require(digest(helper) == helper_hash, "key_source_helper_changed")
    encoded = json.dumps(report, sort_keys=True, indent=2)
    require(len(encoded.encode()) <= MAX_REPORT_BYTES, "key_source_report_limit")
    print(encoded)
    return code


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, exit_on_signal)
    try:
        sys.exit(main())
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(json.dumps({"passed": False, "error": str(error) if isinstance(error, RuntimeError)
                          else "key_source_io_failed"}), file=sys.stderr)
        sys.exit(1)
