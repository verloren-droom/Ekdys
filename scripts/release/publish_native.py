"""Publish a previously Rust-verified native release in the protected CD job only."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
from scripts.release.native import assets, read
from scripts.ekdys_tools.processes import run_process_group


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    args = parser.parse_args()
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("PUBLISH_RELEASE") != "true":
        parser.error("publishing requires explicit protected CD selection")
    record = json.loads(read(args.source / "release.json", 4096))
    target, sequence = record["target"], record["sequence"]
    if (not re.fullmatch(r"[a-z0-9_-]{1,80}", target) or type(sequence) is not int
            or not 0 < sequence < 2**64):
        parser.error("invalid release identity")
    commit = os.environ.get("RELEASE_COMMIT", "")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        parser.error("a fixed commit is required")
    if record["sourceRevision"] != commit:
        parser.error("signed source revision must match the selected promotion checkout")
    # No existing tag is rewritten. One release per target avoids incomplete
    # merging of independently signed targets and parallel release mutations.
    flavor = record["flavor"]
    if flavor not in ("reference", "sqlcipher"):
        parser.error("invalid flavor")
    tag = f"build-{sequence}-{target}-{flavor}"
    with tempfile.TemporaryDirectory(prefix="ekdys-release-assets-") as temporary:
        output = Path(temporary) / "assets"
        assets(args.source, output)
        notes = Path(temporary) / "notes.md"
        notes.write_text(f"Ekdys 0.1.1, build {sequence}, {target}.\n\n"
                         "Verify the signed release record and all SHA-256 values before installation.\n")
        command = ["gh", "release", "create", tag, "--target", commit, "--title", f"Ekdys build {sequence} ({target})",
                   "--notes-file", str(notes), "--latest=false", *map(str, sorted(output.iterdir()))]
        _, code, outlived = run_process_group(command, lambda p: p.wait(timeout=300))
        if code or outlived:
            raise RuntimeError("release publication failed or is unknown; inspect remote state, do not replay automatically")


if __name__ == "__main__":
    main()
