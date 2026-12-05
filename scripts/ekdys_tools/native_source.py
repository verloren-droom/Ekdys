"""Authenticate and bound official native source archives before extraction."""
import hashlib
import io
import tarfile

MAX_ARCHIVE = 32 * 1024 * 1024
MAX_SOURCE = 256 * 1024 * 1024


def verified_source(path, expected):
    """Authenticate the whole bounded archive before interpreting any member."""
    if path.is_symlink() or not path.is_file():
        raise ValueError("source_digest_mismatch")
    with path.open("rb") as stream:
        body = stream.read(MAX_ARCHIVE + 1)
    if len(body) > MAX_ARCHIVE or hashlib.sha256(body).hexdigest() != expected:
        raise ValueError("source_digest_mismatch")
    return body


def extract_source(body, destination, top):
    """Release archives contain ordinary files/directories, never links/hooks."""
    with tarfile.open(fileobj=io.BytesIO(body)) as archive:
        members = []
        names = set()
        total = 0
        for item in archive:
            name = item.name.rstrip("/")
            parts = name.split("/")
            if (not parts or parts[0] != top or any(p in ("", ".", "..") for p in parts)
                    or "\\" in name or not (item.isfile() or item.isdir())
                    or name in names or len(names) >= 30_000 or item.size < 0):
                raise ValueError("source_archive_invalid")
            names.add(name)
            total += item.size
            if total > MAX_SOURCE:
                raise ValueError("source_archive_too_large")
            members.append(item)
        archive.extractall(destination, members=members, filter="data")
    return destination / top
