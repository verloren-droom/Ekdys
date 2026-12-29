"""Read bounded plugin inputs and verify package fingerprints."""
import hashlib
import os
import stat


SCRIPT_ENTRIES = ("plugin.js", "plugin.lua")
MIB = 1024 * 1024
MANIFEST_BYTES = 16 * 1024
SOURCE_BYTES = MIB


def resource_packs(manifest):
    """Yield pack names in logical order without materializing the full bundle."""
    resources = manifest.get('resources', ())
    if resources:
        total = sum(entry['bytes'] for entry in resources)
        size = manifest['resourcePacks']['bytes']
        for number in range((total + size - 1) // size):
            yield f'resources-{number}.bin'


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
