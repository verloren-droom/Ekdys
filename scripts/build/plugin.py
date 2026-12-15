#!/usr/bin/env python3
"""Build an Ekdys plugin archive from a manifest, its entry script, and optional resources."""

import argparse
from contextlib import ExitStack
import hashlib
import io
from itertools import islice
import json
import os
from pathlib import Path
import re
import sys

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.ekdys_tools.plugin_archive import (
    BUNDLE_BYTES, MANIFEST_BYTES, MAX_RESOURCES, RESOURCE_BYTES, SCRIPT_ENTRIES, SOURCE_BYTES,
    package_sha256, read_file, write_archive,
)


RESOURCE_NAME = re.compile(r"[a-z][a-z0-9._-]{0,63}")


def unique_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError(f"duplicate manifest field: {key}")
        fields[key] = value
    return fields


def valid_resource_name(name):
    return (isinstance(name, str) and RESOURCE_NAME.fullmatch(name) is not None
            and not name.endswith(".") and ".." not in name)


def verified_resource_bundle(directory, resources):
    if not isinstance(resources, list) or len(resources) > MAX_RESOURCES:
        raise ValueError("invalid built resource table")
    if not resources:
        return b""
    data = read_file(directory / "resources.bin", BUNDLE_BYTES)
    names = set()
    offset = 0
    for resource in resources:
        if not isinstance(resource, dict) or set(resource) != {"name", "bytes", "sha256"}:
            raise ValueError("invalid built resource")
        name, size = resource["name"], resource["bytes"]
        if (not valid_resource_name(name) or name in names or type(size) is not int
                or not 1 <= size <= RESOURCE_BYTES):
            raise ValueError("invalid built resource")
        end = offset + size
        if end > len(data) or hashlib.sha256(memoryview(data)[offset:end]).hexdigest() != resource["sha256"]:
            raise ValueError("built resource digest mismatch")
        names.add(name)
        offset = end
    if offset != len(data):
        raise ValueError("unexpected trailing resource data")
    return data


def package_files(directory, *, built_entry=None, built_manifest=None, shared_resources=None):
    original = read_file(built_manifest or directory / "plugin.json", MANIFEST_BYTES)
    manifest = parse_manifest(original)
    entry = manifest["entry"]
    script = read_file(built_entry if built_entry is not None else directory / entry, SOURCE_BYTES)
    script.decode("utf-8")
    files = {"plugin.json": original, entry: script}
    add_resources(files, directory, shared_resources, manifest)
    return files


def parse_manifest(original):
    manifest = json.loads(original.decode("utf-8"), object_pairs_hook=unique_fields)
    if not isinstance(manifest, dict):
        raise ValueError("expected a plugin manifest")
    entry = manifest.get("entry")
    if entry not in SCRIPT_ENTRIES:
        raise ValueError("unrecognized plugin script entry")
    return manifest


def add_resources(files, directory, shared_resources, manifest):
    resource_dirs = [directory / "resources"]
    if shared_resources is not None:
        resource_dirs.append(shared_resources)
    if any(path.is_symlink() for path in resource_dirs):
        raise ValueError("resources must be a directory")
    resource_dirs = [path for path in resource_dirs if path.exists()]
    if "resources" in manifest:
        if resource_dirs:
            raise ValueError("built resources and source directory cannot be combined")
        bundle = verified_resource_bundle(directory, manifest["resources"])
        if bundle:
            files["resources.bin"] = bundle
        return
    names = []
    for resource_dir in resource_dirs:
        with os.scandir(resource_dir) as entries:
            names.extend(Path(entry.path) for entry in islice(entries, MAX_RESOURCES + 1 - len(names)))
        if len(names) > MAX_RESOURCES:
            raise ValueError(f"at most {MAX_RESOURCES} resources are supported")
    names.sort(key=lambda path: path.name)
    if len({path.name for path in names}) != len(names):
        raise ValueError("resource names must be unique across shared and target directories")
    metadata, bundle = [], io.BytesIO()
    for path in names:
        name = path.name
        if not valid_resource_name(name):
            raise ValueError(f"invalid resource name: {name}")
        data = read_file(path, min(RESOURCE_BYTES, BUNDLE_BYTES - bundle.tell()))
        metadata.append({"name": name, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()})
        bundle.write(data)
    if metadata:
        manifest["resources"] = metadata
        text = json.dumps(manifest, ensure_ascii=False, allow_nan=False, indent=2).encode("utf-8") + b"\n"
        if len(text) > MANIFEST_BYTES:
            raise ValueError("generated plugin.json exceeds 16 KiB")
        files.update({"plugin.json": text, "resources.bin": bundle.getvalue()})


def prepare_resources(source, shared):
    original = sys.stdin.buffer.read(MANIFEST_BYTES + 1)
    if len(original) > MANIFEST_BYTES:
        raise ValueError("plugin.json exceeds 16 KiB")
    files = {"plugin.json": original}
    add_resources(files, source, shared, parse_manifest(original))
    metadata = files["plugin.json"]
    sys.stdout.buffer.write(len(metadata).to_bytes(4, "big"))
    sys.stdout.buffer.write(metadata)
    sys.stdout.buffer.write(files.get("resources.bin", b""))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="package directory with optional source or built resources")
    destination = parser.add_mutually_exclusive_group(required=True)
    destination.add_argument("output", type=Path, nargs="?", help="new directory for the built files and archive")
    destination.add_argument("--prepare-resources", type=Path, metavar="SHARED", help="read manifest from stdin and stream the manifest and resources")
    args = parser.parse_args()
    try:
        if args.prepare_resources is not None:
            prepare_resources(args.source, args.prepare_resources)
            return
        files = package_files(args.source)
        entry = next(name for name in SCRIPT_ENTRIES if name in files)
        package_digest = package_sha256(files["plugin.json"], files[entry])
        args.output.mkdir(parents=True)
        with ExitStack() as cleanup:
            cleanup.callback(args.output.rmdir)
            for name, data in files.items():
                path = args.output / name
                with path.open("xb") as output:
                    cleanup.callback(path.unlink)
                    output.write(data)
            archive = args.output / "ekdys-plugin.tar.gz"
            write_archive(archive, files)
            cleanup.callback(archive.unlink)
            with archive.open("rb") as stored:
                archive_digest = hashlib.file_digest(stored, "sha256").hexdigest()
            cleanup.pop_all()
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print(json.dumps({"archiveSha256": archive_digest, "sha256": package_digest}))


if __name__ == "__main__":
    main()
