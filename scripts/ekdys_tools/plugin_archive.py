"""Bounded build inputs and deterministic gzip/tar output for public plugin packages."""
import gzip
import hashlib
import io
import json
import os
import stat
import tarfile


SCRIPT_ENTRIES = ("plugin.js", "plugin.lua")
MIB = 1024 * 1024
MANIFEST_BYTES = 16 * 1024
SOURCE_BYTES = MIB
MAX_RESOURCES = 32
RESOURCE_BYTES = 4 * MIB
BUNDLE_BYTES = 8 * MIB


def package_sha256(manifest, script):
    """Fingerprint the exact manifest and script bytes using the package format."""
    digest = hashlib.sha256(b"Ekdys M1 plugin package\0\x01")
    for data in (manifest, script):
        digest.update(len(data).to_bytes(8, "big"))
        digest.update(data)
    return digest.hexdigest()


def read_file(path, limit):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"expected a regular file: {path.name}")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(path, flags), "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode) or not 1 <= info.st_size <= limit:
            raise ValueError(f"{path.name}: expected 1 to {limit} bytes")
        data = source.read(info.st_size + 1)
        if len(data) != info.st_size:
            raise ValueError(f"{path.name}: file size changed while reading")
        return data


def write_archive(path, files):
    output = path.open("xb")
    try:
        with output:
            for level in (9, 0):
                with gzip.GzipFile(fileobj=output, mode="wb", filename="", mtime=0, compresslevel=level) as compressed:
                    with tarfile.open(fileobj=compressed, mode="w|", format=tarfile.USTAR_FORMAT) as tar:
                        for name, data in files.items():
                            header = tarfile.TarInfo(name)
                            header.size = len(data)
                            tar.addfile(header, io.BytesIO(data))
                    expanded = compressed.tell()
                if expanded <= output.tell() * 128:
                    return
                output.seek(0)
                output.truncate()
            raise ValueError("plugin archive exceeds the expansion budget")
    except BaseException:
        path.unlink()
        raise


def write_checksums(path, slug, version, packages):
    """Write the shared Release attachment receipt from exact archive bytes."""
    entries = []
    for target, package_digest, archive in sorted(packages):
        with archive.open("rb") as source:
            archive_digest = hashlib.file_digest(source, "sha256").hexdigest()
        entries.append(dict(target=target, asset=archive.name, packageSha256=package_digest,
                            archiveSha256=archive_digest))
    with path.open("w", encoding="utf-8", newline="\n") as output:
        json.dump(dict(plugin=slug, version=version, packages=entries), output, indent=2)
        output.write("\n")
