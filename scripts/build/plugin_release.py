"""Export verified JavaScript build output as local packages and GitHub Release assets."""
import argparse
import json
import re
from pathlib import Path
import tempfile

from scripts.build.plugin import package_files
from scripts.ekdys_tools.plugin_archive import package_sha256, write_archive, write_checksums


def export(output, inputs):
    if output.exists() or output.is_symlink():
        raise ValueError(f"Choose a new output directory: {output}")
    packages = []
    for directory, script, manifest_path, shared in inputs:
        files = package_files(directory, built_entry=script, built_manifest=manifest_path,
                              shared_resources=shared)
        manifest = json.loads(files["plugin.json"])
        packages.append((manifest, files))
    if not packages:
        raise ValueError("Provide at least one client or server plugin target.")
    first = packages[0][0]
    version = first["version"]
    repository, selector, slug = first.get("repository", "").partition("#release=")
    if (not selector or not repository.startswith("https://github.com/")
            or len(slug) > 80 or not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", slug)
            or not re.fullmatch(r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}", version)):
        raise ValueError("Set repository to the HTTPS repository URL followed by #release=SLUG.")
    targets = set()
    release_identity = ("id", "publisher", "version", "repository")
    for manifest, _ in packages:
        target = manifest["target"]
        if (target not in {"client", "server"} or target in targets or manifest["entry"] != "plugin.js"
                or any(manifest[field] != first[field] for field in release_identity)):
            raise ValueError("Release targets must be distinct and share an ID, publisher, version and repository.")
        targets.add(target)

    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".ekdys-plugin-", dir=output.parent) as temporary:
        staging = Path(temporary) / "output"
        release = staging / "release"
        release.mkdir(parents=True)
        checksums = []
        for manifest, files in packages:
            target = manifest["target"]
            directory = staging / target
            directory.mkdir()
            for name, data in files.items():
                (directory / name).write_bytes(data)
            archive = release / f"{slug}-{target}-v{version}.tar.gz"
            write_archive(archive, files)
            checksums.append((target, package_sha256(files["plugin.json"], files[manifest["entry"]]), archive))
        write_checksums(release / "checksums.json", slug, version, checksums)
        if output.exists() or output.is_symlink():
            raise ValueError(f"Choose a new output directory: {output}")
        staging.rename(output)
    print(f"Built {output} for plugin-{slug}-v{version}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--target", nargs=4, metavar=("DIRECTORY", "BUILT_JS", "BUILT_MANIFEST", "SHARED_RESOURCES"), type=Path, action="append", required=True)
    args = parser.parse_args()
    try:
        export(args.output, args.target)
    except (OSError, KeyError, TypeError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
