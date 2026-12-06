"""Prepare public native release candidates; no signing keys, execution or deployment."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import time

from scripts import ROOT
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools import native_linkage
from scripts.release.version import VERSION, product_version

NAMES = ("ekdys-cli", "ekdys-server", "ekdys-worker", "ekdys-key-provider")
DOMAIN = b"Ekdys native release\0\x01"


def read(path, limit):
    if not stat.S_ISREG(path.lstat().st_mode) or path.stat().st_size > limit:
        raise ValueError("invalid native release file")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if len(data) > limit:
        raise ValueError("native release file too large")
    return data


def prepare(binaries, output, sequence, *, expected_flavor=None):
    if not re.fullmatch(r"[1-9][0-9]{0,19}", sequence) or int(sequence) > 2**64 - 1:
        raise ValueError("invalid native release sequence")
    def identify(program):
        result, code, outlived = run_process_group([str(program.resolve()), "update", "build-info"],
            lambda p: p.communicate(timeout=10), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if code or outlived:
            raise ValueError("native build identity unavailable")
        return json.loads(result[0])
    build = identify(binaries / "ekdys-cli")
    if (identify(binaries / "ekdys-server") != build
            or not re.fullmatch(VERSION, build["version"]) or build["version"] != product_version()):
        raise ValueError("native tool build identities differ")
    target, flavor = build["target"], build["flavor"]
    if not re.fullmatch(r"[a-z0-9_-]{1,80}", target) or flavor not in ("reference", "sqlcipher"):
        raise ValueError("invalid native build identity")
    if expected_flavor is not None and flavor != expected_flavor:
        raise ValueError("actual build flavor differs from requested native release")
    # This native-only builder does not guess cross targets or dereference links.
    files, total = [], 0
    for name in NAMES:
        source = binaries / name
        data = read(source, 64 * 1024 * 1024)
        if not data:
            raise ValueError("empty native executable")
        total += len(data)
        files.append(dict(name=name, bytes=len(data), sha256=hashlib.sha256(data).hexdigest()))
    if total > 128 * 1024 * 1024:
        raise ValueError("native release total too large")
    linkage = native_linkage.verify(binaries, NAMES, target) if flavor == "sqlcipher" else None
    output.mkdir(mode=0o700)
    for item in files:
        destination = output / item["name"]
        with destination.open("xb") as sink, (binaries / item["name"]).open("rb") as source:
            shutil.copyfileobj(source, sink)
        destination.chmod(0o700)
        if hashlib.sha256(read(destination, 64 * 1024 * 1024)).hexdigest() != item["sha256"]:
            raise ValueError("native build changed during preparation")
    now = int(time.time())
    revision = os.environ.get("GITHUB_SHA", "working-tree") if os.environ.get("GITHUB_ACTIONS") == "true" else "working-tree"
    if revision != "working-tree" and not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("invalid source revision")
    raw = json.dumps(dict(format=1, version=build["version"], sequence=int(sequence), target=target,
                          flavor=flavor, sourceRevision=revision, issuedAt=now, expiresAt=now + 31536000, files=files), separators=(",", ":")).encode()
    (output / "release.json").write_bytes(raw)
    (output / "signing-message").write_bytes(DOMAIN + len(raw).to_bytes(8, "big") + raw)
    (output / "SHA256SUMS").write_text("".join(f"{item['sha256']}  {item['name']}\n" for item in files)
                                      + f"{hashlib.sha256(raw).hexdigest()}  release.json\n")
    print(json.dumps(dict(candidate=hashlib.sha256(raw).hexdigest(), target=target,
                          sequence=int(sequence), signed=False, linkage=linkage)))


def attach(source, expected, signature):
    if not re.fullmatch(r"[0-9a-f]{64}", expected) or not re.fullmatch(r"[0-9a-f]{128}", signature):
        raise ValueError("invalid public release selection")
    raw = read(source / "release.json", 4096)
    if hashlib.sha256(raw).hexdigest() != expected:
        raise ValueError("release candidate reference mismatch")
    with (source / "release.sig").open("xb") as sink:
        sink.write(signature.encode("ascii"))
    print("Public signature attached; Rust authentication is still required.")


def assets(source, output):
    """Map already authenticated files to collision-free target asset names."""
    record = json.loads(read(source / "release.json", 4096))
    target = record["target"]
    if not re.fullmatch(r"[a-z0-9_-]{1,80}", target):
        raise ValueError("invalid target")
    output.mkdir(mode=0o700)
    flavor = record["flavor"]
    if flavor not in ("reference", "sqlcipher"):
        raise ValueError("invalid flavor")
    target = f"{target}-{flavor}"
    names = [(n, f"{n}-{target}") for n in NAMES]
    names += [("release.json", f"release-{target}.json"), ("release.sig", f"release-{target}.sig")]
    sums = []
    for original, destination in names:
        raw = read(source / original, 64 * 1024 * 1024)
        (output / destination).write_bytes(raw)
        sums.append(f"{hashlib.sha256(raw).hexdigest()}  {destination}\n")
    (output / f"SHA256SUMS-{target}").write_text("".join(sums))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    prepare_args = commands.add_parser("prepare")
    prepare_args.add_argument("--binaries", type=Path, required=True)
    prepare_args.add_argument("--output", type=Path, required=True)
    prepare_args.add_argument("--sequence", required=True)
    attach_args = commands.add_parser("attach-signature")
    attach_args.add_argument("--source", type=Path, required=True)
    attach_args.add_argument("--expected", required=True)
    attach_args.add_argument("--signature", required=True)
    assets_args = commands.add_parser("assets")
    assets_args.add_argument("--source", type=Path, required=True)
    assets_args.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "prepare":
            prepare(args.binaries, args.output, args.sequence)
        elif args.command == "attach-signature":
            attach(args.source, args.expected, args.signature)
        else:
            assets(args.source, args.output)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"native release preparation failed: {error}\n")


if __name__ == "__main__":
    main()
