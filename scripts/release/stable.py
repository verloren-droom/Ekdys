"""Assemble one immutable stable GitHub Release from verified platform assets."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import FLUTTER_REVISION, PREVIEW_ASSETS
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.validation import unique_fields
from scripts.release.native import NAMES
from scripts.release.version import validate_tag


CLIENT_ASSETS = {platform: PREVIEW_ASSETS[platform] for platform in ('macos', 'android', 'linux')}


def gh(*args):
    (stdout, stderr), code, outlived = run_process_group(
        ['gh', *args], lambda process: process.communicate(timeout=300),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if code or outlived:
        raise RuntimeError(f'GitHub release operation failed ({args[0]}): {stderr.decode(errors="replace").strip()}')
    return stdout


def context():
    if os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('GITHUB_REF_TYPE') != 'tag':
        raise ValueError('Stable publication requires a selected GitHub Actions version tag.')
    tag = validate_tag(os.environ.get('GITHUB_REF_NAME', ''))
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    repository = os.environ['GITHUB_REPOSITORY']
    obj = json.loads(gh('api', f'repos/{repository}/git/ref/tags/{tag}'))['object']
    if obj['type'] == 'tag':
        obj = json.loads(gh('api', f'repos/{repository}/git/tags/{obj["sha"]}'))['object']
    if obj['type'] != 'commit' or obj['sha'] != commit:
        raise ValueError('The remote release tag does not select this checkout.')
    return tag, commit


def draft(tag, *, create=False, allow_published=False):
    repository = os.environ['GITHUB_REPOSITORY']

    def selected():
        pages = json.loads(gh('api', '--paginate', '--slurp', f'repos/{repository}/releases?per_page=100'))
        matches = [release for page in pages for release in page if release['tag_name'] == tag]
        if len(matches) > 1:
            raise ValueError('Multiple releases select the same stable tag.')
        return matches[0] if matches else None

    release = selected()
    if release is None and create:
        gh('release', 'create', tag, '--verify-tag', '--draft', '--title', f'Ekdys {tag}',
           '--notes', 'Ekdys stable release. Verify the native signing record before installation.')
        release = selected()
    if release is None or release['prerelease'] or (not release['draft'] and not allow_published):
        raise ValueError('The selected release must still be a stable draft.')
    return release


def stage_assets(paths, *, schedule=False):
    tag, _ = context()
    paths = tuple(paths)
    names = {path.name for path in paths}
    if not paths or len(names) != len(paths) or any(not path.is_file() or path.is_symlink() for path in paths):
        raise ValueError('Invalid verified release assets.')
    release = draft(tag, create=True)
    expected = {path.name: (path.stat().st_size, 'sha256:' + file_sha256(path)) for path in paths}
    existing = {asset['name']: asset for asset in release['assets']}

    def matches(asset, name):
        return (asset.get('state') == 'uploaded'
                and (asset.get('size'), asset.get('digest')) == expected[name])

    if any(not matches(existing[name], name) for name in names.intersection(existing)):
        raise ValueError('A release asset already exists with different or incomplete bytes. Inspect the draft.')
    remaining = [path for path in paths if path.name not in existing]
    if remaining:
        gh('release', 'upload', tag, *map(str, remaining))
    confirmed = {asset['name']: asset for asset in draft(tag)['assets']}
    if any(name not in confirmed or not matches(confirmed[name], name) for name in names):
        raise ValueError('Release asset upload was not confirmed with the verified bytes.')
    if schedule:
        if required_assets() <= {name for name, asset in confirmed.items() if asset['state'] == 'uploaded'}:
            gh('workflow', 'run', 'stable-release.yml', '--ref', tag)


def stage_client(directory, platform):
    tag, commit = context()
    asset = directory / CLIENT_ASSETS[platform]
    receipt_path = directory / 'package.json'
    if (not receipt_path.is_file() or receipt_path.is_symlink() or receipt_path.stat().st_size > 8192
            or not asset.is_file() or asset.is_symlink()):
        raise ValueError('Missing signed client archive or receipt.')
    receipt = json.loads(receipt_path.read_text(), object_pairs_hook=unique_fields)
    if (receipt.get('version') != tag[1:] or receipt.get('source_revision') != commit
            or receipt.get('flutter_revision') != FLUTTER_REVISION
            or receipt.get('archive' if platform == 'macos' else 'artifact') != asset.name
            or receipt.get('bytes') != asset.stat().st_size or asset.stat().st_size <= 0
            or receipt.get('sha256') != file_sha256(asset)):
        raise ValueError('Signed client receipt does not match this release.')
    if platform == 'macos' and (receipt.get('signing') != 'distribution' or not receipt.get('notarization_id')):
        raise ValueError('The macOS archive requires distribution signing and notarization.')
    if platform == 'android' and not re.fullmatch(r'[0-9a-f]{64}', receipt.get('certificate_sha256', '')):
        raise ValueError('The Android APK requires a verified release certificate.')
    with tempfile.TemporaryDirectory() as temporary:
        public_receipt = Path(temporary) / f'{asset.name}.receipt.json'
        shutil.copyfile(receipt_path, public_receipt)
        stage_assets((asset, public_receipt), schedule=True)


def stage_linux(directory):
    _, commit = context()
    name = CLIENT_ASSETS['linux']
    asset = directory / name
    receipt_path = directory / 'artifact.json'
    if (not asset.is_file() or asset.is_symlink() or not receipt_path.is_file()
            or receipt_path.is_symlink() or receipt_path.stat().st_size > 4096):
        raise ValueError('Missing Linux client candidate or receipt.')
    receipt = json.loads(receipt_path.read_text(), object_pairs_hook=unique_fields)
    expected = os.environ.get('LINUX_RELEASE_SHA256', '')
    public_key = os.environ.get('LINUX_RELEASE_PUBLIC_KEY', '')
    signature = os.environ.get('LINUX_RELEASE_SIGNATURE', '')
    if (not all(re.fullmatch(r'[0-9a-f]{64}', value) for value in (expected, public_key))
            or public_key == '0' * 64 or not re.fullmatch(r'[0-9a-f]{128}', signature)):
        raise ValueError('An independent digest, public Ed25519 key and detached signature are required.')
    if (receipt.get('source_revision') != commit or receipt.get('flutter_revision') != FLUTTER_REVISION
            or receipt.get('platform') != 'linux' or receipt.get('artifact') != name
            or receipt.get('bytes') != asset.stat().st_size or asset.stat().st_size <= 0
            or receipt.get('sha256') != expected or file_sha256(asset) != expected):
        raise ValueError('Linux candidate differs from the selected release.')
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        # The signature covers the exact same source-bound receipt provided to the offline signer.
        public = root / 'public.der'
        public.write_bytes(bytes.fromhex('302a300506032b6570032100' + public_key))
        detached = root / f'{name}.receipt.sig'
        detached.write_bytes(bytes.fromhex(signature))
        subprocess.run(['openssl', 'pkeyutl', '-verify', '-pubin', '-keyform', 'DER', '-inkey', str(public),
                        '-rawin', '-in', str(receipt_path), '-sigfile', str(detached)], check=True, timeout=30)
        public_receipt = root / f'{name}.receipt.json'
        shutil.copyfile(receipt_path, public_receipt)
        stage_assets((asset, public_receipt, detached), schedule=True)


def required_assets():
    names = {name for asset in CLIENT_ASSETS.values() for name in (asset, f'{asset}.receipt.json')}
    matrix = json.loads(Path(__file__).with_name('native_targets.json').read_text())
    for item in matrix['include']:
        target = f'{item["target"]}-{item["flavor"]}'
        names.update(f'{program}-{target}' for program in NAMES)
        names.update((f'release-{target}.json', f'release-{target}.sig', f'SHA256SUMS-{target}'))
    names.add(f'{CLIENT_ASSETS["linux"]}.receipt.sig')
    return names


def publish(sdk):
    tag, _ = context()
    release = draft(tag, allow_published=True)
    repository = os.environ['GITHUB_REPOSITORY']
    assets = json.loads(gh('api', f'repos/{repository}/releases/{release["id"]}/assets?per_page=100'))
    names = {asset['name'] for asset in assets}
    missing = required_assets() - names
    if missing:
        raise ValueError('Release draft is missing verified assets: ' + ', '.join(sorted(missing)))
    if (len(assets) > 64 or len(names) != len(assets) or any(
            asset['state'] != 'uploaded' or asset['size'] <= 0
            or not re.fullmatch(r'sha256:[0-9a-f]{64}', asset.get('digest') or '') for asset in assets)):
        raise ValueError('Release draft contains incomplete or invalid assets.')
    archive = sdk / f'ekdys-plugin-sdk-{tag[1:]}.tgz'
    if not archive.is_file() or archive.is_symlink() or not 0 < archive.stat().st_size <= 4 * 1024 * 1024:
        raise ValueError('Missing verified SDK archive.')
    if archive.name in names:
        existing = next(item for item in assets if item['name'] == archive.name)
        if existing['digest'] != 'sha256:' + file_sha256(archive):
            raise ValueError('Existing SDK archive differs from the verified build.')
    else:
        if not release['draft']:
            raise ValueError('Published release is missing the verified SDK archive.')
        stage_assets((archive,))
    # The upload must be visible with the exact digest before publishing.
    uploaded = json.loads(gh('api', f'repos/{repository}/releases/{release["id"]}/assets?per_page=100'))
    sdk_assets = [item for item in uploaded if item['name'] == archive.name]
    if (len(sdk_assets) != 1 or sdk_assets[0]['state'] != 'uploaded'
            or sdk_assets[0]['size'] != archive.stat().st_size
            or sdk_assets[0]['digest'] != 'sha256:' + file_sha256(archive)):
        raise ValueError('SDK upload is not confirmed.')
    if release['draft']:
        gh('release', 'edit', tag, '--draft=false', '--prerelease=false', '--latest')
    print(f'Published stable release {tag}.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    stage = commands.add_parser('stage-client')
    stage.add_argument('platform', choices=('macos', 'android'))
    stage.add_argument('directory', type=Path)
    linux = commands.add_parser('stage-linux')
    linux.add_argument('directory', type=Path)
    final = commands.add_parser('publish')
    final.add_argument('--sdk', type=Path, required=True)
    args = parser.parse_args()
    if args.command == 'stage-client':
        stage_client(args.directory, args.platform)
    elif args.command == 'stage-linux':
        stage_linux(args.directory)
    else:
        publish(args.sdk)


if __name__ == '__main__':
    main()
