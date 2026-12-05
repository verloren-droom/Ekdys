#!/usr/bin/env python3
"""Check a local SQLCipher build with synthetic files, separate from product storage."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import signal
import stat
import subprocess
import sys
import tempfile
import time

from scripts import ROOT
from scripts.ekdys_tools.check_process import CheckProcess
from scripts.ekdys_tools.processes import exit_on_signal
from scripts.ekdys_tools.sqlcipher import digest, storage_environment
from scripts.ekdys_tools.validation import require


MARKER = b"EKDYS_SQLCIPHER_SYNTHETIC_RECORD_2026_11_05"
AUTHORIZED_VALUE = b"EKDYS_SQLCIPHER_AUTHORIZED_REPLACEMENT_2026_11_05"
REJECTED_VALUE = b"EKDYS_SQLCIPHER_REJECTED_CANDIDATE_2026_11_05"
MAXIMUM_VALUE_PATTERN = b"\xa7" * 64
MAX_FILE_BYTES = 16 * 1024 * 1024
MAX_REPORT_BYTES = 32 * 1024


def snapshot(directory):
    result = {}
    for path in sorted(directory.iterdir()):
        require(path.name in ("record.db", "record.db-wal", "record.db-shm"),
                "storage_check_unexpected_file")
        result[path.name] = {"bytes": path.stat().st_size, "sha256": digest(path, MAX_FILE_BYTES)}
    return result


def check_encrypted_files(directory, files, key, store_ids):
    for name in files:
        data = (directory / name).read_bytes()
        require(all(value not in data for value in (
            MARKER, AUTHORIZED_VALUE, REJECTED_VALUE, MAXIMUM_VALUE_PATTERN,
            b"dev.ekdys.storage", b"ekdys.storage-check.synthetic.v1", key, key.hex().encode(),
        )) and all(context not in data and context.hex().encode() not in data
                   for context in store_ids), "storage_check_plaintext_record")
        if name == "record.db":
            require(not data.startswith(b"SQLite format 3\0"),
                    "storage_check_plaintext_database")


def stage(value, expected):
    fields = {"stage"} if expected in ("closed", "recovery_sealed") else {
        "stage", "cipher_version", "sqlite_version", "provider"}
    require(isinstance(value, dict) and set(value) == fields and value["stage"] == expected,
            "storage_check_unexpected_stage")
    for name in fields - {"stage"}:
        require(isinstance(value[name], str) and
                re.fullmatch(r"[a-zA-Z0-9_. -]{1,64}", value[name]) is not None,
                "storage_check_invalid_identity")
    return value


def _invoke_material(command, environment, parts, expected=None, errors=None):
    """One finite material stream, with the original sole child/pipe owner."""
    require(bool(parts), "storage_check_missing_material_stream")
    with CheckProcess(command, environment) as child:
        for index, part in enumerate(parts):
            child.send(part, eof=index == len(parts) - 1)
        code = child.finish()
        if errors is not None:
            diagnostic = bytes(child.output["stderr"])
            require(code == 1 and not child.output["stdout"]
                    and diagnostic in {(error + "\n").encode() for error in errors},
                    "storage_check_wrong_rejection")
            return {"rejected": diagnostic.decode().strip(), "pid": child.process.pid}
        require(code == 0 and not child.output["stderr"], "storage_check_child_failed")
        value = stage(child.line(), expected)
        require(not child.lines, "storage_check_extra_stage")
        return {"stage": value, "pid": child.process.pid}


def invoke(binary, environment, mode, path, key, store_id, expected=None, errors=None):
    return _invoke_material([str(binary), mode, str(path)], environment,
                            (key, store_id), expected, errors)


def create_closed(binary, environment, directory, key, store_id, store_ids):
    """Observe committed WAL before explicitly requesting a normal checkpoint."""
    with CheckProcess([str(binary), "create", str(directory / "record.db")], environment) as child:
        child.send(memoryview(key))
        child.send(memoryview(store_id))
        ready = stage(child.line(), "wal_ready")
        held = snapshot(directory)
        require(held.get("record.db-wal", {}).get("bytes", 0) > 0,
                "storage_check_wal_missing")
        check_encrypted_files(directory, held, key, store_ids)
        child.send(b"c", eof=True)
        closed = stage(child.line(), "closed")
        require(child.finish() == 0 and not child.output["stderr"] and not child.lines,
                "storage_check_close_failed")
        observation = {"ready": ready, "closed": closed,
                       "pid": child.process.pid, "held_files": held}
    committed = snapshot(directory)
    require("record.db" in committed, "storage_check_database_missing")
    check_encrypted_files(directory, committed, key, store_ids)
    return observation, committed


def copy_files(source, destination, files):
    for filename in files:
        target = destination / filename
        target.write_bytes((source / filename).read_bytes())
        target.chmod(0o600)


def crash_recovery(binary, environment, base, key, store_id, store_ids):
    """Check one live post-COMMIT crash, excluding power loss and other points."""
    directory = base / "crash"
    directory.mkdir(mode=0o700)
    database = directory / "record.db"
    with CheckProcess([str(binary), "create", str(database)], environment) as child:
        child.send(memoryview(key))
        child.send(memoryview(store_id))
        ready = stage(child.line(), "wal_ready")
        held = snapshot(directory)
        require(held.get("record.db-wal", {}).get("bytes", 0) > 0,
                "storage_check_wal_missing")
        check_encrypted_files(directory, held, key, store_ids)
        # Do not send the graceful acknowledgement or EOF. Killing the live
        # owner here exercises committed WAL that has not been checkpointed.
        code = child.crash()
        crash_pid = child.process.pid
    crashed = snapshot(directory)
    require(crashed.get("record.db-wal", {}).get("bytes", 0) > 0,
            "storage_check_crash_wal_missing")
    check_encrypted_files(directory, crashed, key, store_ids)
    database_only = base / "crash-database-only"
    database_only.mkdir(mode=0o700)
    copy_files(directory, database_only, ("record.db",))
    missing_wal = invoke(binary, environment, "open", database_only / "record.db",
                         memoryview(key), memoryview(store_id),
                         errors={"storage_integrity_failed", "storage_context_failed"})
    check_encrypted_files(database_only, snapshot(database_only), key, store_ids)
    require(snapshot(directory) == crashed, "storage_check_copy_changed_original")
    recovered = invoke(binary, environment, "open", database, memoryview(key),
                       memoryview(store_id), expected="verified")
    require(recovered["pid"] != crash_pid, "storage_check_recovery_reused_process")
    recovered_files = snapshot(directory)
    check_encrypted_files(directory, recovered_files, key, store_ids)
    reopened = invoke(binary, environment, "open", database, memoryview(key),
                      memoryview(store_id), expected="verified")
    require(reopened["pid"] not in (crash_pid, recovered["pid"]),
            "storage_check_recovery_reused_process")
    final_files = snapshot(directory)
    check_encrypted_files(directory, final_files, key, store_ids)
    return {"ready": ready, "pid": crash_pid, "exit_code": code,
            "held_files": held, "crashed_files": crashed,
            "database_only_rejected": missing_wal, "recovery": recovered,
            "recovered_files": recovered_files, "reopen": reopened, "closed_files": final_files,
            "scope": "SIGKILL of the live direct child after committed wal_ready, before checkpoint; "
                     "both output pipes reached EOF without stderr or a closed stage; "
                     "not power loss, arbitrary crash points, lost-key recovery or product persistence"}


def authorization_recovery(binary, environment, base, key, store_id, wrong_store_id, store_ids):
    """Exercise current Host decisions and reapproval in two fresh processes."""
    directory = base / "authorized"
    directory.mkdir(mode=0o700)
    database = directory / "record.db"
    created, committed = create_closed(binary, environment, directory, key, store_id, store_ids)
    first = invoke(binary, environment, "authorized", database, memoryview(key),
                   memoryview(store_id), expected="authorized_verified")
    after_first = snapshot(directory)
    check_encrypted_files(directory, after_first, key, store_ids)
    wrong_target = invoke(binary, environment, "authorized", database, memoryview(key),
                          memoryview(wrong_store_id), errors={"storage_context_failed"})
    require(snapshot(directory) == after_first, "storage_check_context_rejection_changed_files")
    # This second fixed stage checks that a different process creates its Host
    # without prior approvals even though the same encrypted record survived.
    fresh = invoke(binary, environment, "authorized", database, memoryview(key),
                   memoryview(store_id), expected="authorized_verified")
    require(first["pid"] != fresh["pid"], "storage_check_recovery_reused_process")
    after_fresh = snapshot(directory)
    check_encrypted_files(directory, after_fresh, key, store_ids)
    reopened = invoke(binary, environment, "open", database, memoryview(key),
                      memoryview(store_id), expected="verified")
    require(reopened["pid"] not in (first["pid"], fresh["pid"]),
            "storage_check_recovery_reused_process")
    closed = snapshot(directory)
    require(closed == after_fresh, "storage_check_reopen_changed_files")
    check_encrypted_files(directory, closed, key, store_ids)
    return {"create": created, "initial_files": committed,
            "current_host": first, "first_closed_files": after_first,
            "wrong_target_rejected": wrong_target, "fresh_process": fresh,
            "fresh_closed_files": after_fresh, "reopen": reopened,
            "closed_files": closed,
            "scope": "independent StorageRead/Write decisions, candidate rollback after revocation, "
                     "disable/enable and same-ID reinstall invalidation before/after fresh approval, "
                     "fresh Host reapproval and explicit connection recovery; "
                     "no saved authorization, trusted key provisioning or lost-key recovery"}


def transaction_failure_recovery(binary, environment, base, key, store_id, store_ids):
    """Check transaction failures, bounded WAL maintenance and explicit recovery."""
    directory = base / "transaction-failures"
    directory.mkdir(mode=0o700)
    created, _ = create_closed(binary, environment, directory, key, store_id, store_ids)
    failed = invoke(binary, environment, "failures", directory / "record.db", memoryview(key),
                    memoryview(store_id), expected="failures_verified")
    committed = snapshot(directory)
    check_encrypted_files(directory, committed, key, store_ids)
    reopened = invoke(binary, environment, "open", directory / "record.db", memoryview(key),
                      memoryview(store_id), expected="verified")
    require(failed["pid"] != reopened["pid"], "storage_check_recovery_reused_process")
    require(snapshot(directory) == committed, "storage_check_reopen_changed_files")
    return {"create": created, "failures": failed, "reopen": reopened,
            "closed_files": committed,
            "scope": "real deferred constraint COMMIT failure and SQLITE_FULL transaction rollback, "
                     "pre-write WAL maintenance, pinned-reader busy and non-WAL connection retirement, "
                     "transaction state checks, explicit reopen and new authorized operations; "
                     "not power loss, filesystem I/O failure or all crash points"}


def _recovery_snapshot(directory):
    """Identify only our private finite recovery files, never their contents."""
    result = {}
    for path in sorted(directory.rglob("*")):
        require(not path.is_symlink(), "storage_check_recovery_file_type")
        if path.is_dir():
            require(path.stat().st_mode & 0o777 == 0o700,
                    "storage_check_recovery_directory_mode")
            continue
        require(path.stat().st_mode & 0o777 == 0o600,
                "storage_check_recovery_file_mode")
        result[str(path.relative_to(directory))] = {
            "bytes": path.stat().st_size, "sha256": digest(path, MAX_FILE_BYTES)}
    return result


def _contains_erased_key(data, identities):
    """Detect destroyed 32-byte keys using one-way scan identities only."""
    if not identities:
        return False
    view = memoryview(data)
    for offset in range(max(0, len(data) - 31)):
        if hashlib.sha256(view[offset:offset + 32]).digest() in identities:
            return True
    for match in re.finditer(rb"(?=([0-9a-fA-F]{64}))", data):
        if hashlib.sha256(bytes.fromhex(match.group(1).decode("ascii"))).digest() in identities:
            return True
    return False


def _check_recovery_materials(directory, materials, erased_keys):
    for path in sorted(directory.rglob("*")):
        require(not path.is_symlink(), "storage_check_recovery_file_type")
        if not path.is_file():
            continue
        require(path.stat().st_size <= MAX_FILE_BYTES, "storage_check_file_limit")
        data = path.read_bytes()
        require(all(material not in data and material.hex().encode() not in data
                    for material in materials if material), "storage_check_plaintext_recovery_material")
        require(not _contains_erased_key(data, erased_keys),
                "storage_check_plaintext_erased_key")
        require(all(value not in data for value in (
            MARKER, AUTHORIZED_VALUE, REJECTED_VALUE, MAXIMUM_VALUE_PATTERN,
            b"dev.ekdys.storage", b"ekdys.storage-check.synthetic.v1")),
                "storage_check_plaintext_record")


def independent_recovery(binary, environment, base):
    """Recover an encrypted random DEK without retaining or resending that DEK."""
    directory = base / "independent-recovery"
    directory.mkdir(mode=0o700)
    data_directory = directory / "database"
    envelopes = directory / "envelopes"
    missing = directory / "missing"
    for path in (data_directory, envelopes, missing):
        path.mkdir(mode=0o700)
    database = data_directory / "record.db"
    envelope = envelopes / "record.recovery"
    absent_database = missing / "record.db"
    absent_envelope = missing / "record.recovery"
    key = bytearray(os.urandom(32))
    root = bytearray(os.urandom(32))
    other_key = bytearray(os.urandom(32))
    other_root = bytearray(os.urandom(32))
    wrong_root = bytearray(root)
    wrong_root[0] ^= 1
    store_id = bytearray(os.urandom(16))
    other_store_id = bytearray(os.urandom(16))
    epoch = 1
    materials = [root, other_root, wrong_root, store_id, other_store_id]
    root_identities = {hashlib.sha256(material).digest() for material in (root, other_root)}
    erased_keys = set()
    rejected = {}

    def recover_parts(material=root, target=store_id, version=epoch):
        return (memoryview(material), memoryview(target), version.to_bytes(8, "big"))

    def reject(name, parts, error, recovery_file=envelope, mode="recover", database_file=database):
        before = _recovery_snapshot(directory)
        command = [str(binary), mode]
        command.extend((str(database_file), str(recovery_file)) if mode == "recover"
                       else (str(recovery_file),))
        result = _invoke_material(command, environment, parts, errors={error})
        require(_recovery_snapshot(directory) == before,
                "storage_check_recovery_rejection_changed_files")
        require(not absent_database.exists(), "storage_check_recovery_created_database")
        rejected[name] = result["rejected"]

    try:
        require(len({hashlib.sha256(material).digest()
                     for material in (key, root, other_key, other_root, wrong_root)}) == 5
                and store_id != other_store_id, "storage_check_recovery_generation_failed")
        created, initial_files = create_closed(binary, environment, data_directory, key,
                                               store_id, (store_id, other_store_id))
        raw_open = invoke(binary, environment, "open", database, memoryview(key),
                          memoryview(store_id), expected="verified")
        require(snapshot(data_directory) == initial_files,
                "storage_check_recovery_initial_open_changed_files")
        seal = _invoke_material(
            [str(binary), "seal-recovery", str(envelope)], environment,
            (memoryview(root), memoryview(key), memoryview(store_id), epoch.to_bytes(8, "big")),
            expected="recovery_sealed")
        other_envelope = envelopes / "other.recovery"
        other_seal = _invoke_material(
            [str(binary), "seal-recovery", str(other_envelope)], environment,
            (memoryview(other_root), memoryview(other_key), memoryview(other_store_id),
             epoch.to_bytes(8, "big")), expected="recovery_sealed")
        require(envelope.stat().st_size == other_envelope.stat().st_size == 68,
                "storage_check_recovery_envelope_size")
        require(envelope.read_bytes()[:8] == other_envelope.read_bytes()[:8] == b"EKDYSRK1",
                "storage_check_recovery_envelope_header")
        _check_recovery_materials(directory, (*materials, key, other_key), ())
        # Keep only non-reversible scan identities after real in-place destruction.
        # No subsequent recover input has a raw-key slot or fallback material.
        erased_keys.update(hashlib.sha256(material).digest() for material in (key, other_key))
        for material in (key, other_key):
            material[:] = b"\0" * len(material)
            require(not any(material), "storage_check_recovery_key_not_cleared")
            material.clear()
        require(not key and not other_key, "storage_check_recovery_key_not_cleared")

        for name, parts, error in (
            ("absent_root", (b"",), "storage_recovery_root_input"),
            ("short_root", (memoryview(root)[:31],), "storage_recovery_root_input"),
            ("absent_context", (memoryview(root),), "storage_recovery_context_input"),
            ("short_context", (memoryview(root), memoryview(store_id)[:15]),
             "storage_recovery_context_input"),
            ("absent_epoch", (memoryview(root), memoryview(store_id)),
             "storage_recovery_epoch_input"),
            ("short_epoch", (memoryview(root), memoryview(store_id), b"\0" * 7),
             "storage_recovery_epoch_input"),
            ("zero_epoch", recover_parts(version=0), "storage_recovery_epoch_invalid"),
            ("trailing_input", (*recover_parts(), b"x"), "storage_input_trailing"),
            ("wrong_root", recover_parts(material=wrong_root), "storage_recovery_integrity_failed"),
            ("wrong_context", recover_parts(target=other_store_id),
             "storage_recovery_integrity_failed"),
            ("wrong_epoch", recover_parts(version=epoch + 1), "storage_recovery_integrity_failed"),
        ):
            reject(name, parts, error)

        def reject_seal(name, included, shortened, error, recovery_file):
            # A root belongs to exactly one attempt and is destroyed even on
            # failure. Only its non-reversible identity survives for scanning.
            attempt_root = bytearray(os.urandom(32))
            attempt_key = bytearray(os.urandom(32))
            parts = []
            try:
                root_identity = hashlib.sha256(attempt_root).digest()
                require(root_identity not in root_identities and attempt_root != attempt_key,
                        "storage_check_recovery_root_reused")
                root_identities.add(root_identity)
                parts = [memoryview(attempt_root), memoryview(attempt_key), memoryview(store_id),
                         (0 if name == "seal_zero_epoch" else epoch).to_bytes(8, "big"), b"x"][:included]
                if shortened:
                    parts[-1] = parts[-1][:-1]
                reject(name, parts or (b"",), error, recovery_file, "seal-recovery")
                _check_recovery_materials(directory, (*materials, attempt_root, attempt_key), erased_keys)
            finally:
                parts.clear()
                for material in (attempt_root, attempt_key):
                    erased_keys.add(hashlib.sha256(material).digest())
                    material[:] = b"\0" * len(material)
                    require(not any(material), "storage_check_recovery_key_not_cleared")
                    material.clear()

        for name, included, shortened, error in (
            ("seal_absent_root", 0, False, "storage_recovery_root_input"),
            ("seal_short_root", 1, True, "storage_recovery_root_input"),
            ("seal_absent_key", 1, False, "storage_recovery_key_input"),
            ("seal_short_key", 2, True, "storage_recovery_key_input"),
            ("seal_absent_context", 2, False, "storage_recovery_context_input"),
            ("seal_short_context", 3, True, "storage_recovery_context_input"),
            ("seal_absent_epoch", 3, False, "storage_recovery_epoch_input"),
            ("seal_short_epoch", 4, True, "storage_recovery_epoch_input"),
            ("seal_zero_epoch", 4, False, "storage_recovery_epoch_invalid"),
            ("seal_trailing", 5, False, "storage_input_trailing"),
        ):
            reject_seal(name, included, shortened, error, missing / (name + ".recovery"))
        reject_seal("seal_existing_envelope", 4, False, "storage_recovery_file_failed", envelope)

        original = envelope.read_bytes()
        variants = {
            "bad_header": (b"x" + original[1:], "storage_recovery_format_invalid"),
            "truncated_envelope": (original[:-1], "storage_recovery_format_invalid"),
            "extra_envelope": (original + b"x", "storage_recovery_format_invalid"),
        }
        for name, offset in (("nonce_changed", 8), ("ciphertext_changed", 20), ("tag_changed", 52)):
            changed = bytearray(original)
            changed[offset] ^= 1
            variants[name] = (changed, "storage_recovery_integrity_failed")
        for name, (contents, error) in variants.items():
            path = envelopes / (name + ".recovery")
            with open(path, "xb", opener=lambda file, flags: os.open(file, flags, 0o600)) as output:
                require(output.write(contents) == len(contents), "storage_check_short_write")
            reject(name, recover_parts(), error, path)
        reject("missing_envelope", recover_parts(), "storage_recovery_file_failed", absent_envelope)
        reject("swapped_target_envelope", recover_parts(material=other_root),
               "storage_recovery_integrity_failed", other_envelope)
        reject("wrong_root_before_open", recover_parts(material=wrong_root),
               "storage_recovery_integrity_failed", database_file=absent_database)
        reject("missing_database", recover_parts(), "storage_open_failed", database_file=absent_database)

        # These intentionally invalid filesystem entries live outside the
        # private-file snapshot and never carry plaintext material.
        probes = base / "independent-recovery-file-probes"
        probes.mkdir(mode=0o700)
        link = probes / "linked.recovery"
        link.symlink_to(envelope)
        fifo = probes / "fifo.recovery"
        os.mkfifo(fifo, mode=0o600)
        public = probes / "public.recovery"
        with open(public, "xb", opener=lambda file, flags: os.open(file, flags, 0o600)) as output:
            require(output.write(original) == len(original), "storage_check_short_write")
        public.chmod(0o644)
        for name, path in (("linked_envelope", link), ("fifo_envelope", fifo),
                           ("public_envelope", public)):
            before = path.lstat()
            content = digest(path) if stat.S_ISREG(before.st_mode) else None
            target = path.readlink() if stat.S_ISLNK(before.st_mode) else None
            reject(name, recover_parts(), "storage_recovery_file_failed", path)
            after = path.lstat()
            require((before.st_dev, before.st_ino, before.st_mode, before.st_size)
                    == (after.st_dev, after.st_ino, after.st_mode, after.st_size)
                    and (content is None or digest(path) == content)
                    and (target is None or path.readlink() == target),
                    "storage_check_recovery_rejection_changed_probe")

        def recover():
            result = _invoke_material(
                [str(binary), "recover", str(database), str(envelope)], environment,
                recover_parts(), expected="authorized_verified")
            _check_recovery_materials(directory, materials, erased_keys)
            return result

        envelope_before = digest(envelope)
        first = recover()
        fresh = recover()
        require(first["pid"] != fresh["pid"]
                and {first["pid"], fresh["pid"]}.isdisjoint(
                    (created["pid"], raw_open["pid"], seal["pid"], other_seal["pid"])),
                "storage_check_recovery_reused_process")
        require(digest(envelope) == envelope_before,
                "storage_check_recovery_changed_envelope")
        closed_files = snapshot(data_directory)
        _recovery_snapshot(directory)
        result = {
            "create": created, "raw_open": raw_open, "sealed": seal, "other_sealed": other_seal,
            "rejections": rejected, "recovered": first, "fresh_process": fresh,
            "closed_files": closed_files, "envelope": {"bytes": 68, "sha256": envelope_before},
            "original_dek_cleared_before_recover": True,
            "scope": "independent random recovery root unwraps the original DEK only inside fresh helpers; "
                     "new Host starts unapproved and explicitly grants new read/write operations; "
                     "original authorization journey checks exact revisions and restores the marker; "
                     "no system key provisioning, durable identity/revocation, root backup or rotation qualification",
        }
        encoded = json.dumps(result, sort_keys=True).encode()
        require(all(material not in encoded and material.hex().encode() not in encoded
                    for material in materials), "storage_check_secret_in_report")
        require(not _contains_erased_key(encoded, erased_keys),
                "storage_check_erased_key_in_report")
        return result
    finally:
        for material in (key, other_key, *materials):
            material[:] = b"\0" * len(material)


def journey(binary, environment):
    key, wrong = bytearray(), bytearray()
    store_id, other_store_id, crash_store_id, authorized_store_id, failure_store_id = (
        bytearray() for _ in range(5))
    try:
        key.extend(os.urandom(32))
        wrong.extend(key)
        wrong[0] ^= 1
        for context in (store_id, other_store_id, crash_store_id, authorized_store_id, failure_store_id):
            context.extend(os.urandom(16))
        require(store_id != other_store_id and store_id != crash_store_id
                and other_store_id != crash_store_id
                and all(authorized_store_id != context
                        for context in (store_id, other_store_id, crash_store_id))
                and all(failure_store_id != context
                        for context in (store_id, other_store_id, crash_store_id, authorized_store_id)),
                "storage_check_context_generation_failed")
        store_ids = (store_id, other_store_id, crash_store_id, authorized_store_id, failure_store_id)
        with tempfile.TemporaryDirectory(prefix="ekdys-storage-check-") as temporary:
            # macOS may spell its temp root through /var -> /private/var.
            # Resolve our own newly created directory before SQLite NOFOLLOW.
            base = Path(temporary).resolve(strict=True)
            original = base / "original"
            original.mkdir(mode=0o700)
            database = original / "record.db"
            observations = {}
            observations["create"], committed = create_closed(
                binary, environment, original, key, store_id, store_ids)
            for name, material in (("absent_key", b""), ("truncated_key", memoryview(key)[:31]),
                                   ("wrong_key", memoryview(wrong))):
                errors = {"absent_key": {"storage_key_input"}, "truncated_key": {"storage_key_input"},
                          "wrong_key": {"storage_integrity_failed"}}
                observations[name] = invoke(binary, environment, "open", database, material,
                                             memoryview(store_id) if name == "wrong_key" else b"",
                                             errors=errors[name])
                require(snapshot(original) == committed, "storage_check_rejection_changed_files")
            invalid_input = base / "invalid-input"
            invalid_input.mkdir(mode=0o700)
            input_rejections = {}
            for name, material, context, error in (
                ("absent_key", b"", b"", "storage_key_input"),
                ("truncated_key", memoryview(key)[:31], b"", "storage_key_input"),
                ("absent_context", memoryview(key), b"", "storage_context_input"),
                ("truncated_context", memoryview(key), memoryview(store_id)[:15], "storage_context_input"),
            ):
                input_rejections[name] = invoke(binary, environment, "create", invalid_input / "record.db",
                                                material, context, errors={error})
                require(not list(invalid_input.iterdir()), "storage_check_invalid_input_created_files")
            observations["create_input_rejections"] = input_rejections
            for name, context in (("absent_context", b""),
                                  ("truncated_context", memoryview(store_id)[:15])):
                observations[name] = invoke(binary, environment, "open", database, memoryview(key),
                                            context, errors={"storage_context_input"})
                require(snapshot(original) == committed, "storage_check_rejection_changed_files")
            observations["duplicate_create"] = invoke(binary, environment, "create", database,
                                                       memoryview(key), memoryview(store_id),
                                                       errors={"storage_create_failed"})
            require(snapshot(original) == committed, "storage_check_duplicate_changed_files")
            observations["reopen"] = invoke(binary, environment, "open", database,
                                             memoryview(key), memoryview(store_id), expected="verified")
            require(snapshot(original) == committed, "storage_check_reopen_changed_files")
            other = base / "other-target"
            other.mkdir(mode=0o700)
            other_create, other_committed = create_closed(
                binary, environment, other, key, other_store_id, store_ids)
            binding = {"create_other": other_create, "closed_files": other_committed}
            for name, directory, expected_id, before in (
                ("first_as_second", original, other_store_id, committed),
                ("second_as_first", other, store_id, other_committed),
            ):
                binding[name] = invoke(binary, environment, "open", directory / "record.db",
                                       memoryview(key), memoryview(expected_id),
                                       errors={"storage_context_failed"})
                require(snapshot(directory) == before, "storage_check_context_rejection_changed_files")
            for name, directory, expected_id, before in (
                ("first_recovery", original, store_id, committed),
                ("second_recovery", other, other_store_id, other_committed),
            ):
                binding[name] = invoke(binary, environment, "open", directory / "record.db",
                                       memoryview(key), memoryview(expected_id), expected="verified")
                require(snapshot(directory) == before, "storage_check_context_recovery_changed_files")
            observations["target_binding"] = binding
            for name in ("corrupted", "truncated"):
                directory = base / name
                directory.mkdir(mode=0o700)
                target = directory / "record.db"
                copy_files(original, directory, committed)
                data = bytearray(database.read_bytes())
                require(len(data) > 512, "storage_check_database_too_small")
                if name == "corrupted":
                    data[-1] ^= 1
                else:
                    del data[len(data) // 2:]
                target.write_bytes(data)
                target.chmod(0o600)
                damaged = snapshot(directory)
                check_encrypted_files(directory, damaged, key, store_ids)
                observations[name] = invoke(binary, environment, "open", target,
                                             memoryview(key), memoryview(store_id),
                                             errors={"storage_integrity_failed"})
                require(snapshot(directory) == damaged, "storage_check_rejection_changed_files")
                require(snapshot(original) == committed, "storage_check_copy_changed_original")
            missing = base / "missing"
            missing.mkdir(mode=0o700)
            observations["missing_database"] = invoke(binary, environment, "open", missing / "record.db",
                                                      memoryview(key), memoryview(store_id),
                                                      errors={"storage_open_failed"})
            require(not list(missing.iterdir()), "storage_check_open_created_database")
            observations["recovery"] = invoke(binary, environment, "open", database,
                                               memoryview(key), memoryview(store_id), expected="verified")
            require(snapshot(original) == committed, "storage_check_recovery_changed_files")
            crash = crash_recovery(binary, environment, base, key, crash_store_id, store_ids)
            observations["committed_wal_crash"] = crash
            authorization = authorization_recovery(
                binary, environment, base, key, authorized_store_id, other_store_id, store_ids)
            observations["authorization_recovery"] = authorization
            failures = transaction_failure_recovery(
                binary, environment, base, key, failure_store_id, store_ids)
            observations["transaction_failure_recovery"] = failures
            independent = independent_recovery(binary, environment, base)
            observations["independent_recovery"] = independent
            ready = observations["create"]["ready"]
            identity = {name: value for name, value in ready.items() if name != "stage"}
            for verified in (observations["reopen"]["stage"], observations["recovery"]["stage"],
                             binding["create_other"]["ready"], crash["ready"],
                             binding["first_recovery"]["stage"], binding["second_recovery"]["stage"],
                             crash["recovery"]["stage"], crash["reopen"]["stage"],
                             authorization["create"]["ready"],
                             authorization["current_host"]["stage"],
                             authorization["fresh_process"]["stage"],
                             authorization["reopen"]["stage"], failures["create"]["ready"],
                             failures["failures"]["stage"], failures["reopen"]["stage"],
                             independent["create"]["ready"], independent["raw_open"]["stage"],
                             independent["recovered"]["stage"], independent["fresh_process"]["stage"]):
                require({field: value for field, value in verified.items() if field != "stage"} == identity,
                        "storage_check_reopened_engine_changed")
            result = {"journey": observations, "closed_files": committed}
            encoded = json.dumps(result, sort_keys=True).encode()
            require(len(encoded) <= MAX_REPORT_BYTES, "storage_check_report_limit")
            require(all(material not in encoded and material.hex().encode() not in encoded
                        for material in (key, wrong, *store_ids)),
                    "storage_check_secret_in_report")
            require(all(value not in encoded for value in
                        (MARKER, AUTHORIZED_VALUE, REJECTED_VALUE, MAXIMUM_VALUE_PATTERN)),
                    "storage_check_record_in_report")
            return result
    finally:
        key[:] = b"\0" * len(key)
        wrong[:] = b"\0" * len(wrong)
        for context in (store_id, other_store_id, crash_store_id, authorized_store_id, failure_store_id):
            context[:] = b"\0" * len(context)


def prepare_storage(prefix):
    """Rebuild only this tool's dev artifacts and identify it for trusted controllers."""
    environment, native = storage_environment(prefix)
    target = ROOT / "target/storage-check"
    manifest = str(ROOT / "tools/storage-check/Cargo.toml")
    deadline = time.monotonic() + 180
    # Cargo can call a package fresh even after a same-named cached copy has
    # replaced its shared output. Rebuild this tool alone, retaining dependencies.
    clean_command = [environment["CARGO"], "clean", "--manifest-path", manifest,
                     "-p", "ekdys-storage-check", "--profile", "dev", "--locked", "--offline",
                     "--target-dir", str(target)]
    remaining = deadline - time.monotonic()
    require(remaining > 0, "storage_check_build_deadline")
    with CheckProcess(clean_command, environment, timeout=remaining, budget=131072, stages=False) as clean:
        require(clean.finish() == 0, "storage_check_clean_failed")
        clean_digest = {name: hashlib.sha256(value).hexdigest() for name, value in clean.output.items()}
    remaining = deadline - time.monotonic()
    require(remaining > 0, "storage_check_build_deadline")
    command = [environment["CARGO"], "build", "--manifest-path", manifest,
               "--locked", "--offline", "--target-dir", str(target)]
    with CheckProcess(command, environment, timeout=remaining, budget=131072, stages=False) as build:
        require(build.finish() == 0, "storage_check_build_failed")
        build_digest = {name: hashlib.sha256(value).hexdigest() for name, value in build.output.items()}
    require(time.monotonic() < deadline, "storage_check_build_deadline")
    binary = target / "debug/ekdys-storage-check"
    report = {"passed": True, "rust_toolchain": environment["RUSTUP_TOOLCHAIN"],
              "clean_output_sha256": clean_digest,
              "build_output_sha256": build_digest,
              "artifacts": {**native,
                            "controller": digest(Path(__file__)), "tool": digest(binary),
                            "tool_sources": {
                                str(path.relative_to(ROOT)): digest(path)
                                for path in sorted((ROOT / "tools/storage-check/src").rglob("*.rs"))},
                            "core_sources": {
                                str(path.relative_to(ROOT)): digest(path)
                                for path in sorted([ROOT / "crates/ekdys-core/Cargo.toml",
                                                    *(ROOT / "crates/ekdys-core/src").rglob("*.rs")])},
                            "tool_lock": digest(ROOT / "tools/storage-check/Cargo.lock"),
                            "tool_manifest": digest(ROOT / "tools/storage-check/Cargo.toml")},
              "scope": "local synthetic current Host authorization, SQLCipher target binding and "
                       "one post-COMMIT SIGKILL/WAL recovery point; independent encrypted DEK recovery "
                       "after controller clears the original DEK, with fresh Host reapproval; "
                       "no product persistence, trusted system key provisioning, root backup/rotation, "
                       "durable identity/revocation, network, arbitrary crash-point or power-loss qualification"}
    return binary, environment, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlcipher-prefix", type=Path, required=True,
                        help="explicit prefix of the prepared local official SQLCipher native build")
    arguments = parser.parse_args()
    require(os.name == "posix", "storage_check_posix_required")
    # This CLI alone owns the synthetic keys. Children inherit this restriction.
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    binary, environment, report = prepare_storage(arguments.sqlcipher_prefix)
    report.update(journey(binary, environment))
    report["temporary_materials_removed"] = True
    output = json.dumps(report, sort_keys=True, indent=2)
    require(len(output.encode()) <= MAX_REPORT_BYTES, "storage_check_report_limit")
    print(output)
    return 0


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, exit_on_signal)
    try:
        sys.exit(main())
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(json.dumps({"passed": False, "error": str(error) if isinstance(error, RuntimeError)
                          else "storage_check_io_failed"}), file=sys.stderr)
        sys.exit(1)
