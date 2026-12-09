"""Assemble one immutable stable GitHub Release from verified platform assets."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import FLUTTER_REVISION, PREVIEW_ASSETS, versioned_client_asset
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.validation import unique_fields
from scripts.release import client_manifest
from scripts.release.client_manifest import client_assets
from scripts.release.notes import release_notes
from scripts.release.version import VERSION, validate_tag


def publication_ready(tag, names):
    if {client_manifest.NAME, client_manifest.BACKUP} & names:
        return bool(client_manifest.package_names(tag, names))
    required = {name for platform in ('android', 'ios', 'macos', 'windows') for name in client_assets(platform, tag)}
    linux = versioned_client_asset(PREVIEW_ASSETS['linux'], tag)
    linux_signed = {linux, client_manifest.receipt_name(linux), client_manifest.LINUX_SIGNATURE}
    return required <= names and (linux_signed <= names or set(client_assets('linux', tag)) <= names)


def gh(*args):
    (stdout, stderr), code, outlived = run_process_group(
        ['gh', *args], lambda process: process.communicate(timeout=300),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if code or outlived:
        raise RuntimeError(f'GitHub release operation failed ({args[0]}): {stderr.decode(errors="replace").strip()}')
    return stdout


def tagged_commit(tag):
    repository = os.environ['GITHUB_REPOSITORY']
    obj = json.loads(gh('api', f'repos/{repository}/git/ref/tags/{tag}'))['object']
    if obj['type'] == 'tag':
        obj = json.loads(gh('api', f'repos/{repository}/git/tags/{obj["sha"]}'))['object']
    if obj['type'] != 'commit':
        raise ValueError('The remote release tag must select a commit.')
    return obj['sha']


def default_branch():
    with open(os.environ['GITHUB_EVENT_PATH'], encoding='utf-8') as event_file:
        event = json.load(event_file)
    branch = event['repository']['default_branch']
    if not isinstance(branch, str) or not branch:
        raise ValueError('The GitHub workflow event must identify the default branch.')
    return branch


def context(tag=None):
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        raise ValueError('Stable publication belongs to a protected GitHub Actions workflow.')
    if tag is not None:
        if os.environ.get('GITHUB_REF') != f'refs/heads/{default_branch()}' or not re.fullmatch('v' + VERSION, tag):
            raise ValueError('Select a stable version tag from the default branch.')
        return tag, tagged_commit(tag)
    if os.environ.get('GITHUB_REF_TYPE') != 'tag':
        raise ValueError('Stable publication requires a selected GitHub Actions version tag.')
    tag = validate_tag(os.environ.get('GITHUB_REF_NAME', ''))
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    if tagged_commit(tag) != commit:
        raise ValueError('The remote release tag does not select this checkout.')
    return tag, commit


def find_release(tag):
    repository = os.environ['GITHUB_REPOSITORY']
    pages = json.loads(gh('api', '--paginate', '--slurp', f'repos/{repository}/releases?per_page=100'))
    matches = [release for page in pages for release in page if release['tag_name'] == tag]
    if len(matches) > 1:
        raise ValueError('Multiple releases select the same stable tag.')
    return matches[0] if matches else None


def draft(tag, *, create=False, allow_published=False):
    release = find_release(tag)
    if release is None and create:
        server = tag.startswith('server-')
        title = f'Ekdys Server {tag.removeprefix("server-")}' if server else f'Ekdys {tag}'
        notes = (f'服务端部署包和原生签名更新。\n\n[快速部署](https://github.com/'
                 f'{os.environ["GITHUB_REPOSITORY"]}/blob/{tag.removeprefix("server-")}/apps/ekdys-server/README.md#快速部署)'
                 if server else release_notes(tag))
        try:
            gh('release', 'create', tag, '--verify-tag', '--draft', '--title', title, '--notes', notes)
        except RuntimeError:
            # A concurrent signing or archive job may have created the same draft.
            if find_release(tag) is None:
                raise
        release = find_release(tag)
    if release is None or release['prerelease'] or (not release['draft'] and not allow_published):
        raise ValueError('The selected release must still be a stable draft.')
    return release


def upload_assets(tag, paths, *, schedule=False, allow_published=False):
    paths = tuple(paths)
    names = {path.name for path in paths}
    if not paths or len(names) != len(paths) or any(not path.is_file() or path.is_symlink() for path in paths):
        raise ValueError('Invalid verified release assets.')
    release = draft(tag, create=True, allow_published=allow_published)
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
    confirmed = {asset['name']: asset for asset in draft(tag, allow_published=allow_published)['assets']}
    if any(name not in confirmed or not matches(confirmed[name], name) for name in names):
        raise ValueError('Release asset upload was not confirmed with the verified bytes.')
    if schedule and publication_ready(tag, {
        name for name, asset in confirmed.items() if asset['state'] == 'uploaded'
    }):
        gh('workflow', 'run', 'stable-release.yml', '--ref', default_branch(), '-f', f'version={tag}')


def refresh_latest(tag, release_id):
    repository = os.environ['GITHUB_REPOSITORY']
    endpoint = f'repos/{repository}/releases/assets'

    def attachments():
        return {asset['name']: asset for asset in json.loads(
            gh('api', f'repos/{repository}/releases/{release_id}/assets?per_page=100'))}

    def read(asset):
        if asset['state'] != 'uploaded' or not 0 < asset['size'] <= client_manifest.MAX_METADATA:
            raise ValueError(f'Invalid update metadata asset: {asset["name"]}')
        raw = gh('api', '-H', 'Accept: application/octet-stream', f'{endpoint}/{asset["id"]}')
        if len(raw) != asset['size'] or 'sha256:' + sha256(raw).hexdigest() != asset['digest']:
            raise ValueError(f'Update metadata digest mismatch: {asset["name"]}')
        return raw

    def rename(asset, name):
        changed = json.loads(gh('api', '--method', 'PATCH', f'{endpoint}/{asset["id"]}', '-f', f'name={name}'))
        if changed['name'] != name or changed['id'] != asset['id'] or changed['digest'] != asset['digest']:
            raise ValueError('The update metadata rename was not confirmed.')

    def delete(asset):
        gh('api', '--method', 'DELETE', f'{endpoint}/{asset["id"]}')

    assets = attachments()
    contents, receipts = client_manifest.assemble(tag, assets.values(), read)
    digest = 'sha256:' + sha256(contents).hexdigest()
    current = assets.get(client_manifest.NAME)
    backup = assets.get(client_manifest.BACKUP)
    if current is None or current['digest'] != digest:
        with tempfile.TemporaryDirectory() as temporary:
            staged_name = f'latest-{digest[7:23]}.json'
            staged = Path(temporary) / staged_name
            staged.write_bytes(contents)
            upload_assets(tag, (staged,), allow_published=True)
            candidate = attachments()[staged_name]
            if candidate['digest'] != digest or candidate['size'] != len(contents):
                raise ValueError('The staged update metadata was not confirmed.')
            if current is not None:
                if backup is not None:
                    delete(backup)
                rename(current, client_manifest.BACKUP)
                backup = current
            try:
                rename(candidate, client_manifest.NAME)
            except Exception:
                if backup is not None and client_manifest.NAME not in attachments():
                    rename(backup, client_manifest.NAME)
                raise
    active = attachments()[client_manifest.NAME]
    if read(active) != contents:
        raise ValueError('The public update metadata was not confirmed.')
    for receipt in receipts:
        delete(receipt)
    if backup is not None:
        delete(backup)


def stage_android(directory, selection):
    tag, commit = selection
    asset = directory / PREVIEW_ASSETS['android']
    receipt_path = directory / 'package.json'
    if (not receipt_path.is_file() or receipt_path.is_symlink() or receipt_path.stat().st_size > 8192
            or not asset.is_file() or asset.is_symlink()):
        raise ValueError('Missing signed client archive or receipt.')
    receipt = json.loads(receipt_path.read_text(), object_pairs_hook=unique_fields)
    if (receipt.get('version') != tag[1:] or receipt.get('source_revision') != commit
            or receipt.get('flutter_revision') != FLUTTER_REVISION
            or receipt.get('artifact') != asset.name
            or receipt.get('bytes') != asset.stat().st_size or asset.stat().st_size <= 0
            or receipt.get('sha256') != file_sha256(asset)):
        raise ValueError('Signed client receipt does not match this release.')
    if not re.fullmatch(r'[0-9a-f]{64}', receipt.get('certificate_sha256', '')):
        raise ValueError('The Android APK requires a verified release certificate.')
    with tempfile.TemporaryDirectory() as temporary:
        published = Path(temporary) / versioned_client_asset(asset.name, tag)
        shutil.copyfile(asset, published)
        public_receipt = Path(temporary) / client_manifest.receipt_name(published.name)
        public_receipt.write_text(json.dumps({**receipt, 'artifact': published.name}, indent=2) + '\n')
        upload_assets(tag, (published, public_receipt), schedule=True)


def stage_linux(directory, tag=None):
    tag, commit = context(tag)
    name = PREVIEW_ASSETS['linux']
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
        detached = root / client_manifest.LINUX_SIGNATURE
        detached.write_bytes(bytes.fromhex(signature))
        subprocess.run(['openssl', 'pkeyutl', '-verify', '-pubin', '-keyform', 'DER', '-inkey', str(public),
                        '-rawin', '-in', str(receipt_path), '-sigfile', str(detached)], check=True, timeout=30)
        published = root / versioned_client_asset(asset.name, tag)
        public_receipt = root / client_manifest.receipt_name(published.name)
        shutil.copyfile(receipt_path, public_receipt)
        shutil.copyfile(asset, published)
        upload_assets(tag, (published, public_receipt, detached), schedule=True, allow_published=True)


def publish(sdk, tag):
    release = draft(tag, allow_published=True)
    repository = os.environ['GITHUB_REPOSITORY']
    assets = json.loads(gh('api', f'repos/{repository}/releases/{release["id"]}/assets?per_page=100'))
    names = {asset['name'] for asset in assets}
    if not publication_ready(tag, names):
        raise ValueError('Release is missing verified assets for one or more client platforms.')
    if any(name.startswith('previous-') for name in names):
        raise ValueError('Remove archived build assets from the draft before publication.')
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
        upload_assets(tag, (archive,))
    # The upload must be visible with the exact digest before publishing.
    uploaded = json.loads(gh('api', f'repos/{repository}/releases/{release["id"]}/assets?per_page=100'))
    sdk_assets = [item for item in uploaded if item['name'] == archive.name]
    if (len(sdk_assets) != 1 or sdk_assets[0]['state'] != 'uploaded'
            or sdk_assets[0]['size'] != archive.stat().st_size
            or sdk_assets[0]['digest'] != 'sha256:' + file_sha256(archive)):
        raise ValueError('SDK upload is not confirmed.')
    refresh_latest(tag, release['id'])
    if release['draft']:
        gh('release', 'edit', tag, '--draft=false', '--prerelease=false', '--latest')
    print(f'Published stable release {tag}.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    linux = commands.add_parser('stage-linux')
    linux.add_argument('directory', type=Path)
    linux.add_argument('--tag')
    final = commands.add_parser('publish')
    final.add_argument('--sdk', type=Path, required=True)
    final.add_argument('--tag', required=True)
    final.add_argument('--commit', required=True)
    args = parser.parse_args()
    if args.command == 'stage-linux':
        stage_linux(args.directory, args.tag or None)
    else:
        if not re.fullmatch(r'[0-9a-f]{40}', args.commit):
            parser.error('Publication requires the verified source commit.')
        try:
            tag, commit = context(args.tag)
        except ValueError as error:
            parser.error(str(error))
        if commit != args.commit:
            parser.error('The stable version tag no longer selects the verified source commit.')
        publish(args.sdk, tag)


if __name__ == '__main__':
    main()
