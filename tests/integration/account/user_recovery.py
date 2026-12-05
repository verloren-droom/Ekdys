"""Real private-terminal recovery selection; synthetic secrets arrive by pipe only."""
import json
import os
from pathlib import Path
import sys

from tests.support.terminal import Terminal


def main():
    binary, admin, users, mail, roots = map(Path, sys.argv[1:])
    selected = json.loads(sys.stdin.buffer.read(4097))
    originals = {p: p.read_bytes() for p in (admin, users, mail, users.with_name(users.name + ".attempts.enc"))}
    for scenario in ("wrong-id", "decline-target", "cancel", "decline-send", "new-legal-selection"):
        log = users.parent / (scenario + ".json")
        tty = Terminal(sys.executable, ["-m", "scripts.setup.private",
            "--server", binary, "--log", log, "users", "recover", admin, selected["deployment"],
            selected["adminHash"], users, selected["userHash"], mail, selected["mailHash"], roots])
        try:
            tty.answer("Type PRIVATE:", "PRIVATE")
            tty.answer("Administrator root (", selected["adminRoot"])
            tty.answer("Administrator password (", selected["adminPassword"])
            tty.answer("User directory root (", selected["userRoot"])
            tty.answer("Mail root for the selected", selected["mailRoot"])
            tty.answer("Recover ordinary account ID (", "user:" + "0" * 32 if scenario == "wrong-id" else selected["userId"])
            if scenario == "wrong-id":
                error = tty.finish(False)
                assert b"user_recovery_rejected" in error
                assert b"cli-device@example.test" not in tty.data
            else:
                tty.until("Type RECOVER:")
                assert b"cli-device@example.test" in tty.data
                if scenario == "cancel":
                    os.write(tty.master, b"\x03")
                    error = tty.finish(False)
                    assert b"terminal_cancelled" in error
                else:
                    os.write(tty.master, b"NO\n" if scenario == "decline-target" else b"RECOVER\n")
                    if scenario != "decline-target":
                        tty.answer("Type SEND ONCE:", "NO")
                    error = tty.finish(False)
                    assert b"terminal_confirmation" in error
            report = json.loads(log.read_bytes())
            assert report == dict(version=1, operation="users.recover", status="failed", exitCode=1)
            assert log.stat().st_mode & 0o777 == 0o600
            for name in ("adminRoot", "userRoot", "mailRoot", "adminPassword", "userPassword"):
                assert selected[name].encode() not in tty.data and selected[name].encode() not in error
            assert all(p.read_bytes() == body for p, body in originals.items())
        finally:
            tty.close()
    print("administrator private recovery: 5 selection/refusal scenarios passed; no mail submitted")


if __name__ == "__main__":
    main()
