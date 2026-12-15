"""Check the OS credential adapter across process restarts with synthetic data."""

import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def test_account(executable, *operations, env=None):
    for operation in operations:
        subprocess.run([executable, operation], check=True, timeout=5, env=env)


def gdbus(method, *args):
    return subprocess.check_output([
        "gdbus", "call", "--session", "--timeout", "2",
        "--dest", "org.freedesktop.secrets", "--object-path", "/org/freedesktop/secrets",
        "--method", f"org.freedesktop.Secret.Service.{method}", *args,
    ], text=True, timeout=3)


def linux_session(executable, directory):
    with subprocess.Popen([
        "gnome-keyring-daemon", "--foreground", "--unlock", "--components=secrets",
        "--control-directory", directory,
    ], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as daemon:
        try:
            with daemon.stdin as password:
                password.write(b"synthetic fixture password\n")
            subprocess.run([
                "gdbus", "wait", "--session", "--timeout", "4", "org.freedesktop.secrets",
            ], check=True, timeout=5)
            test_account(executable, "create-key", "write", "read", "replace", "read-replacement",
                         "remove", "read-key", "write")
            alias = gdbus("ReadAlias", "default")
            collection = re.search(r"objectpath '(/org/freedesktop/secrets/collection/\w+)'", alias)
            if collection is None:
                raise RuntimeError("Test service did not return its persistent collection")
            gdbus("Lock", f"['{collection[1]}']")
            test_account(executable, "unavailable", "locked-key")
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=2)
            except subprocess.TimeoutExpired:
                daemon.kill()


def main():
    mode, executable, *rest = sys.argv[1:]
    if mode == "linux-session":
        linux_session(executable, rest[0])
    elif mode == "linux":
        with tempfile.TemporaryDirectory(prefix="ekdys-account-fixture-") as directory:
            env = os.environ.copy()
            env.update({
                "HOME": directory,
                "XDG_CONFIG_HOME": directory,
                "XDG_DATA_HOME": directory,
                "XDG_RUNTIME_DIR": directory,
                "DBUS_SESSION_BUS_ADDRESS": f"unix:path={Path(directory) / 'absent'}",
            })
            env.pop("GNOME_KEYRING_CONTROL", None)
            test_account(executable, "unavailable", "locked-key", env=env)
            env.pop("DBUS_SESSION_BUS_ADDRESS")
            subprocess.run([
                "dbus-run-session", "--", sys.executable, __file__,
                "linux-session", executable, directory,
            ], check=True, timeout=30, env=env)
    elif mode == "windows":
        try:
            test_account(executable, "create-key", "write", "read", "replace", "read-replacement",
                         "remove", "read-key")
        finally:
            test_account(executable, "remove", "remove-key")
    else:
        raise ValueError(f"Unknown test mode: {mode}")


if __name__ == "__main__":
    main()
