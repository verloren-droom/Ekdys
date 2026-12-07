"""Build identity and receipts shared by client CI and preview staging."""
import json
from pathlib import Path, PurePosixPath
from struct import unpack_from
from zipfile import ZipFile

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.validation import unique_fields


FLUTTER_REVISION = 'ae9b586f34a8443573f82ef57c3bf914a908cbf7'
CLIENT_CHECKS_DIRECTORY = Path('.cache/client-checks')
PREVIEW_ASSETS = {
    'macos': 'Ekdys-macos-arm64.zip',
    'android': 'Ekdys-android-arm64.apk',
    'linux': 'Ekdys-linux-x64.tar.gz',
    'windows': 'Ekdys-windows-x64-preview.zip',
    'ios': 'Ekdys-ios-arm64-unsigned.zip',
}
WINDOWS_TARGET = 'x86_64-pc-windows-msvc'
CLIENT_INSTALLERS = {
    'macos': 'Ekdys-macos-arm64.dmg',
    'windows': 'Ekdys-windows-x64-setup.exe',
}
WINDOWS_BUILD_INFO = 'data/flutter_assets/assets/build-info.json'
WINDOWS_REQUIRED_FILES = frozenset({
    'Ekdys.exe',
    'flutter_windows.dll',
    'msvcp140.dll',
    'vcruntime140.dll',
    'vcruntime140_1.dll',
    'data/app.so',
    'data/icudtl.dat',
    WINDOWS_BUILD_INFO,
})


def verify_windows_archive(path):
    with ZipFile(path) as archive:
        names = [entry.filename for entry in archive.infolist() if not entry.is_dir()]
        windows_names = {name.casefold(): name for name in names}
        if len(windows_names) != len(names):
            raise ValueError('Windows archive contains duplicate file paths.')
        missing = sorted(name for name in WINDOWS_REQUIRED_FILES if name.casefold() not in windows_names)
        if missing:
            raise ValueError('Windows archive is missing: ' + ', '.join(missing))
        check_host_assets(names)
        for name in names:
            if name.lower().endswith(('.exe', '.dll')):
                with archive.open(name) as binary:
                    dos_header = binary.read(64)
                    if len(dos_header) != 64 or dos_header[:2] != b'MZ':
                        raise ValueError(f'Windows archive has an invalid PE header: {name}')
                    pe_offset = unpack_from('<I', dos_header, 60)[0]
                    if not 64 <= pe_offset <= 1024**2:
                        raise ValueError(f'Windows archive has an invalid PE offset: {name}')
                    binary.seek(pe_offset)
                    if binary.read(6) != b'PE\x00\x00\x64\x86':
                        raise ValueError(f'Windows archive has a non-x64 binary: {name}')
        if any(archive.getinfo(windows_names[name.casefold()]).file_size == 0 for name in WINDOWS_REQUIRED_FILES):
            raise ValueError('Windows archive has an empty required file.')
        with archive.open(windows_names[WINDOWS_BUILD_INFO.casefold()]) as resource:
            data = resource.read(4096)
        if len(data) == 4096:
            raise ValueError('Windows build metadata is too large.')
        metadata = json.loads(data, object_pairs_hook=unique_fields)
        client = metadata.get('client') if isinstance(metadata, dict) else None
        if not isinstance(client, dict) or client.get('target') != WINDOWS_TARGET:
            raise ValueError('Windows archive has incorrect build metadata.')


def versioned_client_asset(name, tag):
    platform = name.removeprefix('Ekdys-').replace('-preview.zip', '.zip')
    return f'ekdys-{tag[1:]}-{platform}'


def check_host_assets(names):
    """Reject installed-plugin artifacts and test fixtures in a product bundle."""
    for name in names:
        path = PurePosixPath(name)
        if (path.name in {'plugin.json', 'plugin.js', 'plugin.lua', 'resources.bin', 'ekdys-plugin.tar.gz'}
                or {'fixtures', 'synthetic-plugin', 'chat-journey-package'}.intersection(path.parts)
                or '/flutter_assets/assets/plugins/' in '/' + path.as_posix() + '/'):
            raise RuntimeError(f'Plugin or test resource in product package: {path}')


def check_macos_release_assets(names):
    paths = [PurePosixPath(name) for name in names]
    check_host_assets(paths)
    for path in paths:
        if (path.name in {'.DS_Store', '__preview.dylib', 'kernel_blob.bin',
                          'isolate_snapshot_data', 'vm_snapshot_data'}
                or path.name.endswith(('.dart', '.dill', '.debug.dylib'))
                or {'test', 'tests', '.cache'}.intersection(path.parts)
                or any(part.endswith('.dSYM') for part in path.parts)):
            raise RuntimeError(f'Development artifact in macOS Release package: {path}')


def artifact_identity(name, platform, source_revision):
    return {
        'development_only': True,
        'published': False,
        'flutter_revision': FLUTTER_REVISION,
        'source_revision': source_revision,
        'platform': platform,
        'artifact': name,
    }


def artifact_receipt(artifact, platform, source_revision):
    return {
        **artifact_identity(artifact.name, platform, source_revision),
        'bytes': artifact.stat().st_size,
        'sha256': file_sha256(artifact),
    }
