"""Build identity and receipts shared by client CI and preview staging."""
from pathlib import Path, PurePosixPath

from scripts.ekdys_tools.checksums import file_sha256


FLUTTER_REVISION = 'ae9b586f34a8443573f82ef57c3bf914a908cbf7'
CLIENT_CHECKS_DIRECTORY = Path('.cache/client-checks')
PREVIEW_ASSETS = {
    'macos': 'Ekdys-macos-arm64.zip',
    'android': 'Ekdys-android-arm64.apk',
    'linux': 'Ekdys-linux-x64.tar.gz',
    'windows': 'Ekdys-windows-x64-preview.zip',
    'ios': 'Ekdys-ios-arm64-unsigned.zip',
}


def versioned_client_asset(name, tag):
    platform = name.removeprefix('Ekdys-').replace('-preview.zip', '.zip')
    return f'Ekdys-{tag[1:]}-{platform}'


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
