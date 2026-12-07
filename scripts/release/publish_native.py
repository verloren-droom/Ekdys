"""Publish a previously Rust-verified native release in the protected CD job only."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
from scripts.release.native import assets, read
from scripts.release.server import release_tag
from scripts.release.stable import context, upload_assets


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--tag")
    args = parser.parse_args()
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("PUBLISH_RELEASE") != "true":
        parser.error("publishing requires explicit protected CD selection")
    record = json.loads(read(args.source / "release.json", 4096))
    target, sequence = record["target"], record["sequence"]
    if (not re.fullmatch(r"[a-z0-9_-]{1,80}", target) or type(sequence) is not int
            or not 0 < sequence < 2**64):
        parser.error("invalid release identity")
    tag, commit = context(args.tag)
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        parser.error("a fixed commit is required")
    if record["sourceRevision"] != commit:
        parser.error("signed source revision must match the selected promotion checkout")
    flavor = record["flavor"]
    if flavor not in ("reference", "sqlcipher"):
        parser.error("invalid flavor")
    if tag != f'v{record["version"]}':
        parser.error("signed native release does not match the selected version tag")
    with tempfile.TemporaryDirectory(prefix="ekdys-release-assets-") as temporary:
        output = Path(temporary) / "assets"
        assets(args.source, output)
        upload_assets(release_tag(tag, commit), sorted(output.iterdir()), allow_published=True)


if __name__ == "__main__":
    main()
