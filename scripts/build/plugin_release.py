"""Export built JavaScript as local packages and optional GitHub Release assets."""
import argparse
import json
import re
from pathlib import Path
import shutil
import tempfile

from scripts.build.plugin import package_files
from scripts.ekdys_tools.plugin_archive import package_sha256, write_archive, write_checksums


def existing_output(output, replace):
    if output.is_symlink():
        raise ValueError(f"Choose a new output directory: {output}")
    if not output.exists():
        return False
    if replace and output.is_dir():
        allowed = {"plugin.json", "plugin.js", "resources.bin", "package.sha256", ".DS_Store"}
        targets = [output / target for target in ("client", "server") if (output / target).exists()]
        if ({path.name for path in output.iterdir()} <= {"client", "server", "release", ".DS_Store"}
                and targets and all((target / "plugin.json").is_file()
                    and (target / "plugin.js").is_file() and {file.name for file in target.iterdir()} <= allowed
                    for target in targets)):
            return True
    raise ValueError(f"Choose a new output directory or replace an existing plugin build: {output}")


def export(output, inputs, *, replace=False):
    existing_output(output, replace)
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
    release = bool(selector and repository.startswith("https://github.com/"))
    if ((release and (len(slug) > 80 or not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", slug)))
            or not re.fullmatch(r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}", version)):
        raise ValueError("Invalid plugin version or GitHub release selector.")
    targets = set()
    release_identity = ("id", "publisher", "version", "repository")
    for manifest, _ in packages:
        target = manifest["target"]
        if (target not in {"client", "server"} or target in targets or manifest["entry"] != "plugin.js"
                or any(manifest.get(field) != first.get(field) for field in release_identity)):
            raise ValueError("Release targets must be distinct and share an ID, publisher, version and repository.")
        targets.add(target)

    output.parent.mkdir(parents=True, exist_ok=True)
    temporary = Path(tempfile.mkdtemp(prefix=".ekdys-plugin-", dir=output.parent))
    previous = temporary / "previous"
    try:
        staging = temporary / "output"
        staging.mkdir()
        release_dir = staging / "release"
        if release:
            release_dir.mkdir()
        checksums = []
        for manifest, files in packages:
            target = manifest["target"]
            directory = staging / target
            directory.mkdir()
            for name, data in files.items():
                (directory / name).write_bytes(data)
            if release:
                archive = release_dir / f"{slug}-{target}-v{version}.tar.gz"
                write_archive(archive, files)
                checksums.append((target, package_sha256(files["plugin.json"], files[manifest["entry"]]), archive))
        if release:
            write_checksums(release_dir / "checksums.json", slug, version, checksums)
        if existing_output(output, replace):
            output.rename(previous)
        try:
            staging.rename(output)
        except OSError:
            if previous.exists():
                try:
                    previous.rename(output)
                except OSError as error:
                    raise OSError(f"Could not restore previous output. It is saved in {previous}") from error
            raise
        if previous.exists():
            shutil.rmtree(previous)
    finally:
        if not previous.exists():
            shutil.rmtree(temporary)
    print(f"Built {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--replace", action="store_true", help="replace a previous build after the new export succeeds")
    parser.add_argument("--target", nargs=4, metavar=("DIRECTORY", "BUILT_JS", "BUILT_MANIFEST", "SHARED_RESOURCES"), type=Path, action="append", required=True)
    args = parser.parse_args()
    try:
        export(args.output, args.target, replace=args.replace)
    except (OSError, KeyError, TypeError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
