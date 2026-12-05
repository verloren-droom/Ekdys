"""Private-terminal consumer of fixture credentials received only through a pipe."""
import json
import os
from pathlib import Path
import re
import sys

from tests.support.terminal import Terminal


def main():
    binary, admin, users = map(Path, sys.argv[1:])
    selected = json.loads(sys.stdin.buffer.read(4097))
    originals = {p: p.read_bytes() for p in (admin, users, users.with_name(users.name + ".attempts.enc"))}
    args = ["--users-terminal", "inspect", admin, selected["deployment"],
            selected["adminHash"], users, selected["userHash"]]
    for scenario in ("decline", "cancel", "legal", "recovery"):
        tty = Terminal(binary, args)
        try:
            tty.answer("Type PRIVATE:", "PRIVATE")
            tty.answer("Administrator root (", selected["adminRoot"])
            tty.answer("Administrator password (", selected["adminPassword"])
            tty.answer("User directory root (", selected["userRoot"])
            if scenario == "cancel":
                tty.until("Type INSPECT:")
                os.write(tty.master, b"\x03")
                error = tty.finish(False)
                assert b"terminal_cancelled" in error
            else:
                tty.answer("Type INSPECT:", "INSPECT" if scenario != "decline" else "NO")
                error = tty.finish(scenario != "decline")
                if scenario == "decline":
                    assert b"account_terminal_confirmation" in error
                else:
                    match = re.search(rb'\{"version":1,.*\}', tty.data)
                    assert match is not None, "user_inspection_report_missing"
                    report = json.loads(match.group())
                    assert set(report) == {"version", "recordHash", "revision", "users", "mediaPermissions", "mediaArchiveHash", "mediaArchivedMillis"}
                    assert report["version"] == 1
                    assert report["mediaPermissions"] == []
                    assert report["mediaArchiveHash"] is None and report["mediaArchivedMillis"] == "0"
                    assert report["recordHash"] == selected["userHash"]
                    assert report["users"] == [{"id": selected["userId"],
                        "email": "cli-device@example.test", "enabled": True, "devices": []}]
            if scenario in ("cancel", "decline"):
                assert b"cli-device@example.test" not in tty.data
            for secret in (selected["adminRoot"], selected["userRoot"],
                           selected["adminPassword"], selected["userPassword"]):
                assert secret.encode() not in tty.data and secret.encode() not in error
            assert all(p.read_bytes() == body for p, body in originals.items())
        finally:
            tty.close()
    print("administrator private inspection: 4 scenarios passed")


if __name__ == "__main__":
    main()
