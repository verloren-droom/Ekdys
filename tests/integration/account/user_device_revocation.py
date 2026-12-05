"""Actual private launcher/TTY journey; synthetic secrets arrive only on stdin."""
import json
import os
from pathlib import Path
import re
import sys
import tempfile

from tests.support.terminal import Terminal


def main():
    binary, admin, users = map(Path, sys.argv[1:])
    selected = json.loads(sys.stdin.buffer.read(4097))
    original = users.read_bytes()
    with tempfile.TemporaryDirectory() as folder:
        for scenario in ("decline", "wrong-hash", "legal"):
            log = Path(folder) / (scenario + ".json")
            args = ["-m", "scripts.setup.private", "--server", str(binary), "--log", str(log),
                    "users", "revoke-devices", str(admin), selected["deployment"],
                    selected["adminHash"], str(users), selected["userHash"], selected["userId"]]
            tty = Terminal(sys.executable, args)
            try:
                tty.answer("Type PRIVATE:", "PRIVATE")
                tty.answer("Administrator root (", selected["adminRoot"])
                tty.answer("Administrator password (", selected["adminPassword"])
                tty.answer("User directory root (", selected["userRoot"])
                tty.answer("Device generation (", "ALL")
                tty.answer("Type REVOKE:", "NO" if scenario == "decline" else "REVOKE")
                if scenario != "decline":
                    tty.until("exact candidate hash to publish:")
                    match = re.search(rb"User directory candidate hash: ([0-9a-f]{64})", tty.data)
                    assert match
                    candidate = match.group(1).decode()
                    answer = "0" * 64 if scenario == "wrong-hash" else candidate
                    os.write(tty.master, answer.encode() + b"\n")
                error = tty.finish(scenario == "legal")
                assert json.loads(log.read_text()) == dict(version=1, operation="users.revoke-devices",
                    status="succeeded" if scenario == "legal" else "failed", exitCode=0 if scenario == "legal" else 1)
                for secret in (selected["adminRoot"], selected["userRoot"], selected["adminPassword"], selected["userPassword"]):
                    assert secret.encode() not in tty.data and secret.encode() not in error
                    assert secret not in log.read_text()
                if scenario != "legal":
                    assert users.read_bytes() == original
                else:
                    assert users.read_bytes() != original
                    print(json.dumps(dict(recordHash=candidate)))
            finally:
                tty.close()


if __name__ == "__main__":
    main()
