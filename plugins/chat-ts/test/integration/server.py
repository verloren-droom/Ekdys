#!/usr/bin/env python3
"""Run the disposable LAN chat service with synthetic subjects."""
import argparse
import hashlib
import json
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time

from scripts import ROOT
from scripts.ekdys_tools.server_fixture import (
    ServerProcess, certificates, create_credentials_file, default_lan_address,
    initialize_credentials_checkpoint, write_lan_startup_config,
)

USERS = ("a" * 32, "b" * 32)
CHAT_PLUGIN = "dev.ekdys.chat-ts"
STORAGE_APPROVALS = ("approve storage read", "approve storage write")
CONSOLE_SECONDS = 840


def prepare(directory, server, worker, package):
    address = default_lan_address()
    certificates(directory, address)
    subprocess.run(
        ["openssl", "ca", "-batch", "-config", "ca.conf", "-gencrl",
         "-crldays", "1", "-out", "crl.pem"],
        cwd=directory, check=True, capture_output=True, timeout=10,
    )
    reference = directory / "reference" / "storage.json"
    database = directory / "data" / "records.db"
    for parent in (reference.parent, database.parent):
        parent.mkdir(mode=0o700)
    root = secrets.token_bytes(32)
    result = subprocess.run(
        [server, "--prepare-storage-reference", reference, database, secrets.token_hex(16),
         CHAT_PLUGIN, "chat:private", "16", "524288", "1"],
        input=root, check=True, stdout=subprocess.PIPE, timeout=10,
    )
    marker, digest = result.stdout.decode("ascii").split()
    if marker != "storage_reference_prepared" or len(bytes.fromhex(digest)) != 32:
        raise RuntimeError("chat_storage_reference_invalid")
    material = create_credentials_file(
        directory / "credentials.json", server, packages=(package,),
        subjects=tuple(f"subject:{user}" for user in USERS),
    )
    _, trust, control = material
    initialize_credentials_checkpoint(
        server, directory / "credentials.json", directory / "checkpoint" / "current.json",
        trust, control.configuration_hash,
    )
    config = write_lan_startup_config(
        directory, worker, (package,), trust, control.configuration_hash, address,
        storage={"reference": str(reference), "sha256": digest},
    )
    return config, root, material, address


def start(directory, server, worker, package, config, root, material, address, *, create):
    packages = (package,)
    prompt = ServerProcess._approval_prompt("approve app", allow=True, packages=packages)
    process = ServerProcess(
        server, worker, directory, bootstrap_credentials=material, packages=packages,
        startup_consents=(prompt,), startup_config=config, expected_address=address,
    )
    try:
        for command in STORAGE_APPROVALS:
            process.approve(command, allow=True)
        if process._request("create storage" if create else "open storage") != "storage_root_required":
            raise RuntimeError("chat_storage_prompt_invalid")
        process.process.stdin.write(root)
        process.process.stdin.flush()
        if process.line() != "control_ok":
            raise RuntimeError("chat_storage_open_failed")
        require_enabled(process)
        return process
    except BaseException:
        process.close()
        raise


def require_enabled(process):
    if process.status()["application"] != {
        "id": CHAT_PLUGIN, "state": "enabled", "call_error": None, "administration": True,
    }:
        raise RuntimeError("chat_application_not_ready")


def renew_permissions(process):
    for command in ("approve app", *STORAGE_APPROVALS):
        process.approve(command, allow=True)
    require_enabled(process)


def client_material(process, directory):
    return {"origin": process.origin, "root": str(directory / "ca.pem"),
            "subjects": USERS, "credentials": process.credentials}


def run_client(node, mode, material):
    command = [node, "--dns-result-order=ipv4first", Path(__file__).with_name("client.mjs"), mode]
    timeout = CONSOLE_SECONDS if mode == "interactive" else 60
    subprocess.run(command, input=json.dumps(material).encode("utf-8"), check=True, timeout=timeout)


def client(node, mode, process, directory):
    run_client(node, mode, client_material(process, directory))

def moderation(process, command):
    payload = json.dumps(command, ensure_ascii=False, separators=(",", ":"))
    receipt = json.loads(process._request(f"plugin-admin {CHAT_PLUGIN} {payload}"))
    if command.get("operation") == "describe" and (
        receipt.get("status") != "read" or receipt.get("operation") != "describe"
        or receipt.get("revision") is not None
    ):
        raise RuntimeError("chat_moderation_description_invalid")
    if receipt["status"] not in ("read", "committed"):
        raise RuntimeError("chat_moderation_rejected")
    return json.loads(receipt["value"])


def publish_profile(directory, process, output):
    leaf_der = subprocess.check_output(
        ["openssl", "x509", "-in", directory / "server.pem", "-outform", "DER"], timeout=3,
    )
    crl = (directory / "crl.pem").read_bytes()
    roots = directory / "ca.pem"
    profile = {
        "id": "ekdys-chat-test",
        "origin": process.origin,
        "address": process.origin.removeprefix("https://").partition(":")[0],
        "certificate": hashlib.sha256(leaf_der).hexdigest(),
        "crl_sha256": hashlib.sha256(crl).hexdigest(),
        "roots": roots.read_text("ascii"),
        "crls": crl.decode("ascii"),
    }
    path = (output or directory / "server-profile.json").resolve()
    with path.open("x", encoding="utf-8") as target:
        json.dump(profile, target, indent=2)
        target.write("\n")
    print(json.dumps({"origin": process.origin, "profile": str(path), "roots_pem": str(roots)}), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--bin-dir", type=Path, help="use a matching, already built service and chat package")
    source.add_argument("--sqlcipher-prefix", type=Path, help="native SQLCipher installation for local builds")
    parser.add_argument("--node", default=shutil.which("node"))
    parser.add_argument("--profile-out", type=Path,
                        help="new path for the public GUI connection configuration")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--hold-seconds", type=int, choices=range(1, 841), metavar="1..840",
                       help="after testing, keep the HTTPS service available for health checks")
    group.add_argument("--interactive", action="store_true", help="open a local two-subject chat console")
    args = parser.parse_args()
    if args.node is None:
        parser.error("Node 24 is required")
    bins = args.bin_dir
    if bins is None:
        from prepare import build_service
        bins, _ = build_service(args.node, args.sqlcipher_prefix, accounts=False)
    server = (bins / "ekdys-server").resolve(strict=True)
    worker = (bins / "ekdys-worker").resolve(strict=True)
    package = ROOT / "plugins" / "chat-ts" / "dist" / "server"
    with tempfile.TemporaryDirectory(prefix="ekdys-chat-test-") as path:
        directory = Path(path).resolve()
        material = prepare(directory, server, worker, package)
        process = start(directory, server, worker, package, *material, create=True)
        try:
            if args.interactive:
                publish_profile(directory, process, args.profile_out)
                client(args.node, "interactive", process, directory)
            else:
                for locale, title, label, field in (
                    ("en", "Chat administration", "Add blocked term", "Term"),
                    ("zh", "聊天管理", "添加屏蔽词", "词语"),
                    ("zh-Hans-CN", "聊天管理", "添加屏蔽词", "词语"),
                    ("fr", "Chat administration", "Add blocked term", "Term"),
                ):
                    view = moderation(process, {"operation": "describe", "locale": locale})
                    operation = {"id": "word_add", "label": label, "field": field, "wordList": {"items": 16, "bytes": 32}}
                    if view["title"] != title or operation not in view["operations"]:
                        raise RuntimeError("chat_moderation_language_invalid")
                if moderation(process, {"operation": "word_add", "value": "SPAM"}) != {"status": "updated"}:
                    raise RuntimeError("chat_moderation_update_invalid")
                client(args.node, "send", process, directory)
                process.shutdown()
                process = start(directory, server, worker, package, *material, create=False)
                if moderation(process, {"operation": "policy"}) != {
                    "terms": ["spam"], "muted": [], "retractMinutes": 5,
                    "formats": ["png", "txt", "csv", "json", "m4a", "mp4", "jpeg"],
                    "maxCount": 4,
                }:
                    raise RuntimeError("chat_moderation_restore_invalid")
                client(args.node, "recover", process, directory)
                publish_profile(directory, process, args.profile_out)
                if args.hold_seconds:
                    until = time.monotonic() + args.hold_seconds
                    while (remaining := until - time.monotonic()) > 0:
                        if process.process.poll() is not None:
                            raise RuntimeError("chat_server_exited")
                        time.sleep(min(remaining, 1))
        finally:
            if process.process is not None:
                process.shutdown()


if __name__ == "__main__":
    main()
