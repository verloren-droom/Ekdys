"""Round-trip two images through the macOS account bridge and supervised chat service."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from acceptance import ROOT, administrator, check_profile, control, executable
from scripts.build.plugin import package_files, package_sha256
from scripts.ekdys_tools.server_fixture import default_lan_address


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--startup-test", required=True, type=Path)
    parser.add_argument("--account-probe", required=True, type=Path)
    parser.add_argument("--single-parts", action="store_true", help="measure the previous one-part upload format")
    parser.add_argument("--ordinary-sender", action="store_true", help="upload through the ordinary account connection")
    args = parser.parse_args()
    cli = executable(args.bin_dir / "ekdys-cli")
    worker = executable(args.bin_dir / "ekdys-worker")
    native = executable(args.account_probe)
    package = ROOT / "plugins/chat-ts/dist/server"
    files = package_files(package.with_name("client"))
    digest = package_sha256(files["plugin.json"], files["plugin.js"])
    address = str(default_lan_address())
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="ekdys-images-", dir="/tmp") as root:
        directory = Path(root) / "admin"
        directory.mkdir()
        with administrator(directory, executable(args.startup_test), cli, worker, package,
                           address, 480, mailbox="admin@example.test", chat_probe=native) as (endpoint, _, owner):
            library, = Path(root).glob("ekdys-admin-cli-*/client/installed")
            sender = control(endpoint, b"c")
            recipient = control(endpoint, b"1")
            # Account seeding consumes the password login window before this independent test.
            ordinary_login_after = time.monotonic() + 61
            users = [("server-profile.json", sender, recipient), ("chat-login.json", recipient, sender)]
            if args.ordinary_sender:
                users.reverse()
            for mode, (profile, user, peer) in zip(("image-pair-send", "image-pair-read"), users):
                if profile == "chat-login.json":
                    time.sleep(max(0, ordinary_login_after - time.monotonic()))
                request = {**check_profile(directory / profile, cli), "user": user["mailbox"] if profile == "chat-login.json" else user["id"],
                           "password": user["password"], "peer": peer["id"], "library": str(library),
                           "pluginDigest": digest, "singleParts": "yes" if args.single_parts else "no"}
                result = subprocess.run([native, cli, mode], input=json.dumps(request), text=True,
                                        capture_output=True, timeout=280)
                for line in result.stderr.splitlines():
                    if re.fullmatch(r"upload stages [0-9]+ receipts prepare [0-9.]+ transfer [0-9.]+ publish [0-9.]+ seconds|image lookup [12] rows [0-9]+ sizes \[[0-9, ]*\] name (?:true|false)|(?:account|peer|server|plugin|current)_[a-z_]{1,64}|image [12] [0-9]+ bytes [0-9.]+ seconds|workspace (action failed|rejected code): [a-z_0-9-]+", line):
                        print(f"{mode} {line}", flush=True)
                if result.returncode or result.stdout.strip() != mode or owner.poll() is not None:
                    raise RuntimeError(f"{mode} failed")
            print("Both images matched byte for byte; both accounts sent a subsequent message.")


if __name__ == "__main__":
    main()
