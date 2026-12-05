"""Exercise real server/CLI native updates with public synthetic signing material; no network."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from scripts.release import native as native_release
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.processes import run_process_group


def execute(command, expected=0):
    def communicate(process):
        return process.communicate(timeout=90)
    (stdout, stderr), code, outlived = run_process_group(
        [str(v) for v in command], communicate, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if code != expected or outlived:
        raise RuntimeError(f"native update command exited {code}: {stderr.decode(errors='replace')}")
    return stdout, stderr


def journey(binaries):
    binaries = binaries.resolve()
    with tempfile.TemporaryDirectory(prefix="ekdys-native-update-") as temporary:
        root = Path(temporary)
        root.chmod(0o700)
        prefix = root / "installed"
        prefix.mkdir(mode=0o700)
        # Public, fixed test seed; never use this material as a release authority.
        key = root / "synthetic.der"
        key.write_bytes(bytes.fromhex("302e020100300506032b657004220420") + bytes([91]) * 32)
        key.chmod(0o600)
        public, _ = execute(["openssl", "pkey", "-inform", "DER", "-in", key, "-pubout", "-outform", "DER"])
        public = public[-32:].hex()
        cli, server = binaries / "ekdys-cli", binaries / "ekdys-server"

        def candidate(sequence):
            source = root / f"candidate-{sequence}"
            native_release.prepare(binaries, source, str(sequence))
            signature, _ = execute(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key,
                                    "-keyform", "DER", "-in", source / "signing-message"])
            digest = file_sha256(source / "release.json")
            native_release.attach(source, digest, signature.hex())
            return source, digest

        first, one = candidate(1)
        exported = root / "public-assets"
        native_release.assets(first, exported)
        sums = next(exported.glob("SHA256SUMS-*"))
        entries = sums.read_text().splitlines()
        assert len(entries) == 6
        for entry in entries:
            digest, name = entry.split("  ")
            assert file_sha256(exported / name) == digest
        checked, _ = execute([server, "update", "check-local", prefix, public, first])
        assert json.loads(checked)["candidate"] == one
        assert not (prefix / "current").exists()
        execute([cli, "update", "apply-local", prefix, public, first, "none", "0" * 64], 1)
        execute([cli, "update", "apply-local", prefix, public, first, "none", one])
        installed = prefix / "current"
        execute([installed / "ekdys-cli"])
        execute([installed / "ekdys-server", "--help"])
        status, _ = execute([server, "update", "status", prefix, public])
        assert json.loads(status)["current"] == one

        second, two = candidate(2)
        original = (second / "ekdys-worker").read_bytes()
        (second / "ekdys-worker").write_bytes(b"wrong")
        _, rejected = execute([server, "update", "apply-local", prefix, public, second, one, two], 1)
        assert b"update_artifact_mismatch" in rejected, rejected
        assert os.readlink(installed) == one
        # Exact interrupted candidate is retained. Only the synthetic test repairs
        # its owned partial directory to model a completed stage before a crash.
        staged = prefix / two
        (second / "ekdys-worker").write_bytes(original)
        for name in native_release.NAMES:
            shutil.copyfile(second / name, staged / name)
            (staged / name).chmod(0o700)
        execute([cli, "update", "recover", prefix, public, one, two])
        assert os.readlink(installed) == two
        execute([server, "update", "check-local", prefix, public, first], 1)
        execute([prefix / one / "ekdys-cli"], 1)
        execute([installed / "ekdys-cli"])

        third, three = candidate(3)
        def lose_receipt(process):
            process.stdout.close()
            process.stdout = None
            _, diagnostic = process.communicate(timeout=90)
            return diagnostic
        diagnostic, code, outlived = run_process_group(
            [str(v) for v in [cli, "update", "apply-local", prefix, public, third, two, three]],
            lose_receipt, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        assert code == 1 and not outlived and b"update_commit_unknown_delivery_failed" in diagnostic
        status, _ = execute([server, "update", "status", prefix, public])
        assert json.loads(status)["current"] == three
        execute([installed / "ekdys-server", "--help"])
        inputs = {name: file_sha256(binaries / name) for name in native_release.NAMES}
        return dict(passed=True, scenarios=["check", "wrong-confirmation", "initial-install", "real-cli-server",
                    "bad-artifact-preserves-current", "explicit-forward-recovery", "rollback-rejected",
                    "old-executable-rejected", "lost-receipt-unknown", "status-reconciles", "new-legal-operation"],
                    binaries_sha256=inputs, network=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(journey(args.binaries)))


if __name__ == "__main__":
    main()
