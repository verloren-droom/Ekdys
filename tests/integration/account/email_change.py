"""Actual self-mailbox terminal refusals; synthetic secrets arrive by pipe only."""
import json
import os
from pathlib import Path
import sys

from tests.support.terminal import Terminal


def main():
    binary, users, mail, roots = map(Path, sys.argv[1:])
    selected = json.loads(sys.stdin.buffer.read(4097))
    originals = {p: p.read_bytes() for p in (users, mail, mail.with_name(mail.name + ".sends.enc"))}
    attempts = users.with_name(users.name + ".attempts.enc")
    for scenario in ("wrong-password", "same-mailbox", "decline-send", "cancel", "new-legal-selection"):
        prior_attempts = attempts.read_bytes()
        log = users.parent / ("change-" + scenario + ".json")
        tty = Terminal(sys.executable, ["-m", "scripts.setup.private",
            "--server", binary, "--log", log, "users", "change-email", users,
            selected["deployment"], selected["userHash"], mail, selected["mailHash"], roots])
        try:
            tty.answer("Type PRIVATE:", "PRIVATE")
            tty.answer("User directory root (", selected["userRoot"])
            tty.answer("Your ordinary account ID (", selected["userId"])
            tty.answer("Your current password (", "0" * 64 if scenario == "wrong-password" else selected["userPassword"])
            if scenario == "wrong-password":
                error = tty.finish(False)
                assert b"account_unauthorized" in error
            elif scenario == "cancel":
                tty.until("Your NEW mailbox:")
                os.write(tty.master, b"\x03")
                error = tty.finish(False)
                assert b"terminal_cancelled" in error
            else:
                tty.answer("Your NEW mailbox:", "cli-device@EXAMPLE.test" if scenario == "same-mailbox" else "new@example.test")
                if scenario == "same-mailbox":
                    error = tty.finish(False)
                    assert b"user_email_change_rejected" in error
                else:
                    tty.answer("Mail root for the selected", selected["mailRoot"])
                    tty.answer("Type SEND ONCE:", "NO")
                    error = tty.finish(False)
                    assert b"terminal_confirmation" in error
                    assert b"Selected new mailbox: new@example.test" in tty.data
            assert attempts.read_bytes() != prior_attempts
            assert all(p.read_bytes() == body for p, body in originals.items())
            assert json.loads(log.read_bytes()) == dict(version=1, operation="users.change-email", status="failed", exitCode=1)
            assert log.stat().st_mode & 0o777 == 0o600
            for name in ("userRoot", "mailRoot", "userPassword"):
                assert selected[name].encode() not in tty.data and selected[name].encode() not in error
                assert selected[name].encode() not in log.read_bytes()
        finally:
            tty.close()
    print("private self mailbox change: 5 authentication/selection/refusal scenarios passed; no mail submitted")


if __name__ == "__main__":
    main()
