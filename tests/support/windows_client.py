"""Synthetic Windows archive members for client packaging tests."""
from hashlib import sha256
import json
from struct import pack
from zipfile import ZipFile

from scripts.ekdys_tools.client_artifacts import (
    WINDOWS_BUILD_INFO, WINDOWS_REQUIRED_FILES, WINDOWS_TARGET,
)
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS


def windows_archive(path, *, missing=(), replacements=None):
    pe_header = b'MZ' + bytes(58) + pack('<I', 64) + b'PE\x00\x00\x64\x86'
    with ZipFile(path, 'w') as archive:
        for name in sorted(WINDOWS_REQUIRED_FILES.difference(missing)):
            payload = pe_header if name.endswith(('.dll', '.exe')) else b'fixture'
            if name == WINDOWS_BUILD_INFO:
                build = {'version': '1.0.0', 'target': WINDOWS_TARGET}
                digests = {name: sha256(pe_header).hexdigest() for name in RUNTIME_PROGRAMS}
                payload = json.dumps({'client': build, 'cli': {**build, 'flavor': 'reference', 'sha256': digests}})
            archive.writestr(name, (replacements or {}).get(name, payload))
