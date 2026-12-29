"""Refresh the checked-in Flutter messages only when their inputs change."""
import argparse
from hashlib import file_digest, sha256
from pathlib import Path
import subprocess

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256


APP = ROOT / "apps/ekdys-client"
GENERATOR = APP / "tool/localize.mjs"
OUTPUT = APP / "lib/l10n/messages.g.dart"
SDK = ROOT / "sdk/ts"
COMPILER = (
    GENERATOR,
    SDK / "tools/catalog.mjs", SDK / "tools/errors.mjs",
    SDK / "tools/files.mjs", SDK / "tools/generated.mjs",
    SDK / "src/json.ts", SDK / "src/locale.ts", SDK / "src/validation.ts",
)


def source_digest():
    digest = sha256()
    directory = APP / "i18n"
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError(f"Expected a client translations directory: {directory}")
    inputs = list(COMPILER)
    for path in directory.rglob("*"):
        if any(part.startswith(".") for part in path.relative_to(directory).parts):
            continue
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise ValueError(f"Unexpected entry in client translations: {path}")
        inputs.append(path)
    for path in sorted(inputs, key=Path.as_posix):
        digest.update(path.relative_to(ROOT).as_posix().encode("utf-8") + b"\0")
        if not path.is_dir():
            digest.update(file_sha256(path).encode("ascii"))
    return digest.hexdigest()


def _current(fingerprint):
    if OUTPUT.is_symlink() or not OUTPUT.is_file():
        return False
    with OUTPUT.open("rb") as generated:
        header = (f"// Generated from i18n sources. Do not edit.\n// Inputs: {fingerprint}\n// Body: ").encode()
        if generated.read(len(header)) != header:
            return False
        checksum = generated.read(65)
        return checksum == file_digest(generated, "sha256").hexdigest().encode() + b"\n"


def prepare_localization(*, check=False):
    fingerprint = source_digest()
    if not check and _current(fingerprint):
        return
    # A normal Flutter checkout consumes the committed output without Node or npm.
    command = ["node", str(GENERATOR), fingerprint]
    if check:
        command.append("--check")
    subprocess.run(command, cwd=ROOT, check=True)
    if source_digest() != fingerprint or not _current(fingerprint):
        raise RuntimeError("Client translations changed during compilation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Verify the full output without writing it")
    prepare_localization(check=parser.parse_args().check)
