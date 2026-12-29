"""Build identity and receipts shared by client CI and preview staging."""
import json
import re
from hashlib import file_digest
from pathlib import Path, PurePosixPath
import shutil
from struct import unpack_from
from zipfile import ZipFile

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS
from scripts.ekdys_tools.validation import unique_fields


FLUTTER_REVISION = 'ae9b586f34a8443573f82ef57c3bf914a908cbf7'
CLIENT_CHECKS_DIRECTORY = Path('.cache/client-checks')
PREVIEW_ASSETS = {
    'macos': 'Ekdys-macos-arm64.dmg',
    'android': 'Ekdys-android-arm64.apk',
    'linux': 'Ekdys-linux-x64.tar.gz',
    'windows': 'Ekdys-windows-x64-preview-setup.exe',
    'ios': 'Ekdys-ios-arm64-unsigned.ipa',
}
WINDOWS_TARGET = 'x86_64-pc-windows-msvc'
WINDOWS_BUILD_INFO = 'data/flutter_assets/assets/build-info.json'
MACOS_BUILD_INFO = 'Contents/Frameworks/App.framework/Versions/A/Resources/flutter_assets/assets/build-info.json'
WINDOWS_REQUIRED_FILES = frozenset({
    'Ekdys.exe',
    *(name + '.exe' for name in RUNTIME_PROGRAMS),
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
        cli = metadata.get('cli') if isinstance(metadata, dict) else None
        if (not isinstance(client, dict) or client.get('target') != WINDOWS_TARGET
                or not isinstance(cli, dict) or cli.get('target') != WINDOWS_TARGET
                or cli.get('flavor') != 'reference' or not isinstance(client.get('version'), str)
                or cli.get('version') != client['version']):
            raise ValueError('Windows archive has incorrect build metadata.')
        digests = {}
        for name in RUNTIME_PROGRAMS:
            with archive.open(windows_names[name + '.exe']) as binary:
                digests[name] = file_digest(binary, 'sha256').hexdigest()
        if cli.get('sha256') != digests:
            raise ValueError('Windows archive CLI or worker differs from its build metadata.')


def versioned_client_asset(name, tag):
    platform = name.removeprefix('Ekdys-')
    return f'ekdys-{tag[1:]}-{platform}'


def preview_artifact_name(platform):
    return PREVIEW_ASSETS[platform].split('.', 1)[0]


def _build_only(path):
    if path.name in {'.DS_Store', 'Thumbs.db'} or path.name.endswith('.dSYM'):
        return True
    if path.name in {'Headers', 'PrivateHeaders', 'Modules'}:
        parent = path.parent
        if parent.parent.name == 'Versions':
            parent = parent.parent.parent
        return parent.suffix == '.framework'
    return 'flutter_assets' not in path.parts and path.suffix.lower() in {
        '.pdb', '.ilk', '.exp', '.lib', '.debug', '.dwo',
    }


def prepare_release_bundle(bundle):
    """Trim only the build output, before signing and archiving."""
    for path in bundle.rglob('*'):
        if _build_only(path.relative_to(bundle)):
            if path.is_symlink() or not path.is_dir():
                path.unlink()
            else:
                shutil.rmtree(path)
    check_host_assets(path.relative_to(bundle).as_posix() for path in bundle.rglob('*'))


def check_host_assets(names):
    """Check the same release boundary for packaged and unpacked clients."""
    for name in names:
        path = PurePosixPath(name)
        if (path.name in {'plugin.json', 'plugin.js', 'plugin.lua', 'resources.idx', 'ekdys-plugin.tar.gz'}
                or re.fullmatch(r'resources-[0-9]+\.bin', path.name)
                or {'fixtures', 'synthetic-plugin', 'chat-journey-package'}.intersection(path.parts)
                or '/flutter_assets/assets/plugins/' in '/' + path.as_posix() + '/'):
            raise RuntimeError(f'Plugin or test resource in product package: {path}')
        if (_build_only(path) or path.name in {'__preview.dylib', 'kernel_blob.bin',
                          'isolate_snapshot_data', 'vm_snapshot_data'}
                or path.name.endswith(('.dart', '.dill', '.debug.dylib'))
                or {'test', 'tests', '.cache'}.intersection(path.parts)
                or any(part.endswith('.dSYM') for part in path.parts)):
            raise RuntimeError(f'Development artifact in client release package: {path}')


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
