"""Synthetic selection and key input through a real controlling private PTY."""
import hashlib
import json
import os
from pathlib import Path
import re
import sys

from tests.support.terminal import Terminal


def main():
    binary, admin, users = map(Path, sys.argv[1:])
    selected = json.loads(sys.stdin.buffer.read(8193))
    current = selected["userHash"]
    original_admin = admin.read_bytes()
    original_budget = users.with_name(users.name + ".attempts.enc").read_bytes()
    original_store = Path(selected["store"]).read_bytes()
    original_reference = Path(selected["reference"]).read_bytes()
    original_private_reference = Path(selected["privateReference"]).read_bytes()
    history = []
    # Independent expected identity: exact already-pinned artifact and fixed
    # fixture object. Nothing is inferred from a report or pending candidate.
    digest = hashlib.sha256(b"Ekdys shared media.preview\0\x01")
    digest.update(bytes.fromhex(selected["packageHash"]))
    digest.update(bytes.fromhex(selected["storeId"]))
    request = b"\x01\x00\x0f" + (1).to_bytes(8, "big") + b"media:synthetic"
    for field in (selected["plugin"].encode(), b"media:terminal", request):
        digest.update(len(field).to_bytes(4, "big"))
        digest.update(field)
    expected_object = digest.hexdigest()

    def terminal(action):
        tty = Terminal(binary, ["--users-terminal", action, admin, selected["deployment"],
                               selected["adminHash"], users, current])
        try:
            tty.answer("Type PRIVATE:", "PRIVATE")
            tty.answer("Administrator root (", selected["adminRoot"])
            tty.answer("Administrator password (", selected["adminPassword"])
            tty.answer("User directory root (", selected["userRoot"])
            return tty
        except BaseException:
            tty.close()
            raise

    def unchanged():
        assert admin.read_bytes() == original_admin
        assert users.with_name(users.name + ".attempts.enc").read_bytes() == original_budget
        assert Path(selected["store"]).read_bytes() == original_store
        assert Path(selected["reference"]).read_bytes() == original_reference
        assert Path(selected["privateReference"]).read_bytes() == original_private_reference

    def no_secrets(tty, error):
        for name in ("adminRoot", "adminPassword", "userRoot", "storageRoot", "userPassword"):
            assert selected[name].encode() not in tty.data + error, "secret_output"
        assert b"synthetic-private-media-body" not in tty.data + error

    def read_current():
        before = users.read_bytes()
        tty = terminal("inspect")
        try:
            tty.answer("Type INSPECT:", "INSPECT")
            error = tty.finish()
            match = re.search(rb'\{"version":1,.*\}', tty.data)
            assert match, "policy_inspection_missing"
            report = json.loads(match.group())
            assert report["recordHash"] == current
            no_secrets(tty, error)
            unchanged()
            assert users.read_bytes() == before
            return report
        finally:
            tty.close()

    def reject(tty, code):
        error = tty.finish(False)
        assert code.encode() in error, "expected_rejection_missing"
        return None, error

    def edit(tty, scenario):
        tty.answer("Ordinary account ID (", selected["userId"])
        tty.answer("Reviewed package directory (", selected["package"])
        tty.answer("Independently retained package SHA256 (",
                   "00" * 32 if scenario == "wrong-package" else selected["packageHash"])
        if scenario == "wrong-package":
            return reject(tty, "package_reference_mismatch")
        private = scenario == "private-namespace"
        tty.answer("Storage reference file (", selected["privateReference" if private else "reference"])
        tty.answer("Independently retained storage reference SHA256 (",
                   "00" * 32 if scenario == "wrong-reference" else
                   selected["privateReferenceHash" if private else "referenceHash"])
        if scenario == "wrong-reference":
            return reject(tty, "storage_reference_mismatch")
        if private:
            return reject(tty, "user_media_object_invalid")
        tty.answer("Exact record ID (", "media:synthetic")
        tty.answer("Exact positive record revision:", "01" if scenario == "bad-revision" else "1")
        if scenario == "bad-revision":
            return reject(tty, "peer_media_selection_invalid")
        tty.answer("Preview type (", "rgba")
        tty.answer("Policy operation (", "REVOKE" if scenario == "revoke" else "GRANT")
        if scenario != "revoke":
            tty.answer("Grant lifetime seconds (", "900")
        if scenario == "cancel":
            tty.until("Type POLICY:")
            os.write(tty.master, b"\x03")
            return reject(tty, "terminal_cancelled")
        tty.answer("Type POLICY:", "NO" if scenario == "decline" else "POLICY")
        if scenario == "decline":
            return reject(tty, "terminal_confirmation")
        tty.answer("Storage wrapping root (",
                   "33" * 32 if scenario == "wrong-root" else selected["storageRoot"])
        if scenario == "wrong-root":
            return reject(tty, "storage_key_integrity")
        tty.until("paste the exact candidate hash to publish:")
        match = re.search(rb"User directory candidate hash: ([0-9a-f]{64})\r?\nRevision: ([0-9]+)", tty.data)
        assert match, "media_policy_candidate_missing"
        candidate = match[1].decode()
        os.write(tty.master, ("00" * 32 if scenario == "wrong-candidate" else candidate).encode() + b"\n")
        if scenario == "wrong-candidate":
            return reject(tty, "user_directory_confirmation")
        error = tty.finish()
        assert b"media_permission_committed " + candidate.encode() in tty.data
        return candidate, error

    for scenario in ("wrong-package", "wrong-reference", "private-namespace", "bad-revision", "cancel", "decline",
                     "wrong-root", "wrong-candidate", "grant", "revoke", "recover"):
        previous = users.read_bytes()
        tty = terminal("media-permission")
        try:
            candidate, error = edit(tty, scenario)
            no_secrets(tty, error)
            if candidate is None:
                assert users.read_bytes() == previous
            else:
                current = candidate
                assert users.read_bytes() != previous
            unchanged()
        finally:
            tty.close()
        if scenario in ("grant", "revoke", "recover"):
            report = read_current()
            events = report["mediaPermissions"]
            assert len(events) == len(history) + 1 and events[:-1] == history
            event = events[-1]
            assert set(event) == {"revision", "user", "issuer", "issuerHash", "object",
                                  "operation", "issuedMillis", "expiresMillis"}
            assert event["object"] == expected_object and event["user"] == selected["userId"]
            assert event["operation"] == ("revoke" if scenario == "revoke" else "grant")
            assert event["issuerHash"] == selected["adminHash"]
            assert int(event["revision"]) == report["revision"]
            lifetime = int(event["expiresMillis"]) - int(event["issuedMillis"])
            assert lifetime == (0 if scenario == "revoke" else 900000)
            assert report["mediaArchiveHash"] is None and report["mediaArchivedMillis"] == "0"
            history = events

    archive = Path(selected["archive"])
    before = users.read_bytes()
    archive_hash = None
    for scenario in ("decline", "wrong-candidate", "wrong-hash", "inspect-before", "commit", "inspect-after"):
        tty = terminal("media-history")
        inspecting = scenario in ("wrong-hash", "inspect-before", "inspect-after")
        try:
            tty.answer("Media history operation (", "INSPECT" if inspecting else "ARCHIVE")
            tty.answer("Media archive file (", str(archive))
            if inspecting:
                tty.answer("Independently retained archive SHA256 (", "00" * 32 if scenario == "wrong-hash" else archive_hash)
                tty.answer("Type HISTORY:", "HISTORY")
                error = tty.finish(scenario != "wrong-hash")
                if scenario == "wrong-hash":
                    assert b"user_media_archive_mismatch" in error
                else:
                    match = re.search(rb'\{"archiveHash":.*\}', tty.data)
                    assert match, "archive_report_missing"
                    report = json.loads(match.group())
                    assert report["archiveHash"] == archive_hash and report["mediaPermissions"] == history
                    assert report["previousArchiveHash"] is None
                    assert report["sourceHash"] == hashlib.sha256(before).hexdigest()
                    assert report["issuerHash"] == selected["adminHash"]
                    assert b"credential" not in match.group() and b"email" not in match.group()
            else:
                tty.answer("Type ARCHIVE AND REVOKE:", "NO" if scenario == "decline" else "ARCHIVE AND REVOKE")
                if scenario == "decline":
                    error = tty.finish(False)
                    assert b"terminal_confirmation" in error and not archive.exists()
                else:
                    tty.until("paste the exact candidate hash to publish:")
                    found = re.search(rb"Media archive hash: ([0-9a-f]{64})", tty.data)
                    candidate = re.search(rb"User directory candidate hash: ([0-9a-f]{64})", tty.data)
                    assert found and candidate
                    found = found[1].decode()
                    assert archive_hash is None or archive_hash == found
                    archive_hash = found
                    os.write(tty.master, ("00" * 32 if scenario == "wrong-candidate" else candidate[1].decode()).encode() + b"\n")
                    error = tty.finish(scenario == "commit")
                    if scenario == "wrong-candidate":
                        assert b"user_directory_confirmation" in error
                    else:
                        current = candidate[1].decode()
                        assert b"media_history_archived " + current.encode() in tty.data
            no_secrets(tty, error)
            unchanged()
            if scenario not in ("commit", "inspect-after"):
                assert users.read_bytes() == before
            if archive.exists():
                assert hashlib.sha256(archive.read_bytes()).hexdigest() == archive_hash
                assert b"credential" not in archive.read_bytes()
        finally:
            tty.close()
    report = read_current()
    assert report["mediaPermissions"] == [] and report["mediaArchiveHash"] == archive_hash
    assert int(report["mediaArchivedMillis"]) > 0
    archived_millis = report["mediaArchivedMillis"]
    tty = terminal("media-permission")
    try:
        current, error = edit(tty, "recover")
        no_secrets(tty, error)
        unchanged()
    finally:
        tty.close()
    report = read_current()
    assert report["mediaArchiveHash"] == archive_hash and report["mediaArchivedMillis"] == archived_millis
    assert len(report["mediaPermissions"]) == 1 and report["mediaPermissions"][0]["operation"] == "grant"
    print("private media policy/history: 12 policy scenarios, 6 history operations and 5 current queries passed; no body delivered")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        # Keep failure diagnostics within the original supervisor budget. Never
        # print selected material, PTY contents or arbitrary exception messages.
        trace = error.__traceback__
        while trace.tb_next is not None:
            trace = trace.tb_next
        print(f"media_policy_fixture_failed type={type(error).__name__} line={trace.tb_lineno}", file=sys.stderr)
        raise SystemExit(1) from None
