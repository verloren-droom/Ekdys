"""Publish verified first-party plugin archives and their tracked GitHub packages."""
import argparse
from collections import defaultdict
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from scripts import ROOT
from scripts.build.plugin import package_files
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.plugin_archive import package_sha256, read_file, write_archive
from scripts.ekdys_tools.validation import unique_fields
from scripts.release.stable import gh
from scripts.release.version import VERSION


BRANCH = 'plugin-packages'
REF = f'refs/heads/{BRANCH}'
PACKAGE_PATH = re.compile(r'([a-z0-9]+(?:-[a-z0-9]+)*)/dist/(client|server)')


@dataclass(frozen=True)
class Package:
    relative: Path
    role: str
    version: str
    digest: str
    archive: Path


def manifest(raw):
    return json.loads(raw, object_pairs_hook=unique_fields)


def prepare(artifacts, output, repository):
    """Rebuild each archive from the exact files fingerprinted by the trusted CLI."""
    packages = defaultdict(list)
    entries = (ROOT / 'plugins/packages.txt').read_text().splitlines()
    if not entries or len(entries) != len(set(entries)):
        raise ValueError('Plugin package selection must be nonempty and unique.')
    for entry in entries:
        match = PACKAGE_PATH.fullmatch(entry)
        if match is None:
            raise ValueError('Invalid first-party plugin package path.')
        slug, role = match.groups()
        relative = Path('plugins') / entry
        directory = artifacts / relative
        files = package_files(directory)
        built = manifest(files['plugin.json'])
        source = manifest((ROOT / 'plugins' / slug / 'src' / role / 'plugin.json').read_bytes())
        version = built.get('version')
        expected_source = f'https://github.com/{repository}#branch={BRANCH}&path={relative.as_posix()}'
        if (any(built.get(key) != source.get(key) for key in ('id', 'publisher', 'entry', 'version', 'repository'))
                or built.get('target') != role or built.get('repository') != expected_source
                or not isinstance(version, str) or not re.fullmatch(VERSION, version)):
            raise ValueError(f'Built plugin identity differs from its source for {entry}.')
        digest = package_sha256(files['plugin.json'], files[built['entry']])
        if read_file(directory / 'package.sha256', 65) != f'{digest}\n'.encode('ascii'):
            raise ValueError(f'Plugin fingerprint mismatch for {entry}.')
        branch_files = output / 'branch' / relative
        branch_files.mkdir(parents=True)
        for name, data in files.items():
            (branch_files / name).write_bytes(data)
        archive = branch_files / 'ekdys-plugin.tar.gz'
        write_archive(archive, files)
        release_files = output / 'releases' / slug
        release_files.mkdir(parents=True, exist_ok=True)
        published = release_files / f'{slug}-{role}-v{version}.tar.gz'
        shutil.copyfile(archive, published)
        packages[slug].append(Package(relative, role, version, digest, published))
    for slug, group in packages.items():
        if len({item.version for item in group}) != 1:
            raise ValueError(f'Publish all targets of {slug} with the same version.')
        group.sort(key=lambda item: item.role)
    return packages


def git(*args, env=None):
    return subprocess.check_output(['git', *args], cwd=ROOT, env=env, text=True, timeout=60).strip()


def latest_tag(slug, tags):
    pattern = re.compile(f'plugin-{re.escape(slug)}-v({VERSION})')
    matches = [(tuple(map(int, match[1].split('.'))), tag)
               for tag in tags if (match := pattern.fullmatch(tag))]
    return max(matches, default=(None, None))


def release_plugin(slug, packages, repository, commit, tags, releases):
    version = packages[0].version
    number = tuple(map(int, version.split('.')))
    tag = f'plugin-{slug}-v{version}'
    latest, _ = latest_tag(slug, tags)
    if latest is not None and number < latest:
        print(f'{tag} is older than the latest published plugin version.')
        return False
    directory = packages[0].archive.parent
    checksums = directory / 'checksums.json'
    entries = [dict(target=item.role, asset=item.archive.name, packageSha256=item.digest,
                    archiveSha256=file_sha256(item.archive)) for item in packages]
    checksums.write_text(json.dumps(dict(plugin=slug, version=version, packages=entries), indent=2) + '\n')
    attachments = [*(item.archive for item in packages), checksums]
    expected = {path.name: ('sha256:' + file_sha256(path), path.stat().st_size) for path in attachments}
    release = releases.get(tag)
    if release is not None and release['prerelease']:
        raise ValueError(f'{tag} is already in use by a prerelease.')

    def assets_match(assets):
        return (len({asset['name'] for asset in assets}) == len(assets)
                and all(asset['name'] in expected and asset['state'] == 'uploaded'
                        and (asset.get('digest'), asset['size']) == expected[asset['name']] for asset in assets))

    if release is not None and not release['draft']:
        assets = release['assets']
        if len(assets) == len(expected) and assets_match(assets):
            return True
        print(f'{tag} has different package bytes. Increment the plugin version to publish them.')
        return False
    if tag in tags and tags[tag] != commit:
        raise ValueError(f'The unfinished plugin release {tag} selects a different source commit.')
    if tag not in tags:
        gh('api', '--method', 'POST', f'repos/{repository}/git/refs', '-f', f'ref=refs/tags/{tag}', '-f', f'sha={commit}')
    if release is None:
        release = json.loads(gh('api', '--method', 'POST', f'repos/{repository}/releases',
                                '-f', f'tag_name={tag}', '-f', f'name=Ekdys {slug} v{version}',
                                '-f', f'body=Source commit {commit}. Package and archive SHA-256 values are in checksums.json.',
                                '-F', 'draft=true', '-f', 'make_latest=false'))
    if not assets_match(release['assets']):
        raise ValueError(f'{tag} already contains different or incomplete assets.')
    existing = {asset['name'] for asset in release['assets']}
    missing = [str(path) for path in attachments if path.name not in existing]
    if missing:
        gh('release', 'upload', tag, *missing)
    assets = json.loads(gh('api', f'repos/{repository}/releases/{release["id"]}/assets'))
    if len(assets) != len(expected) or not assets_match(assets):
        raise ValueError(f'GitHub has not confirmed all {tag} release assets.')
    gh('release', 'edit', tag, '--draft=false', '--latest=false')
    return True


def publish_branch(output, paths, commit):
    if not paths:
        return
    parent = git('ls-remote', 'origin', REF)
    if parent:
        git('fetch', '--no-tags', '--depth=1', 'origin', REF)
        parent = git('rev-parse', 'FETCH_HEAD')
    env = dict(os.environ, GIT_INDEX_FILE=str(output / 'index'))
    git('read-tree', parent or '--empty', env=env)
    git(f'--work-tree={output / "branch"}', 'add', '-f', '-A', '--', *map(str, paths), env=env)
    tree = git('write-tree', env=env)
    if parent and tree == git('rev-parse', f'{parent}^{{tree}}'):
        return
    parent_arg = ('-p', parent) if parent else ()
    revision = git('-c', 'user.name=github-actions[bot]', '-c',
                   'user.email=41898282+github-actions[bot]@users.noreply.github.com',
                   'commit-tree', tree, *parent_arg, '-m', 'chore(plugins): publish verified packages',
                   '-m', f'Built from {commit}.')
    git('push', 'origin', f'{revision}:{REF}')
    print(f'Published {BRANCH} at {revision}.')


def publish(artifacts):
    repository = os.environ['GITHUB_REPOSITORY']
    branch = os.environ['DEFAULT_BRANCH']
    commit = git('rev-parse', 'HEAD')
    remote = json.loads(gh('api', f'repos/{repository}/git/ref/heads/{branch}'))['object']['sha']
    if commit != remote:
        print('A newer default branch commit is available. Its checks will select the next build.')
        return
    runs = json.loads(gh('api', f'repos/{repository}/actions/workflows/ci.yml/runs?head_sha={commit}&event=push&branch={branch}'))
    if not runs['workflow_runs'] or runs['workflow_runs'][0]['conclusion'] != 'success':
        raise ValueError('Product checks must succeed for the selected default branch commit.')
    tags = {tag['name']: tag['commit']['sha'] for page in json.loads(
        gh('api', '--paginate', '--slurp', f'repos/{repository}/tags?per_page=100')) for tag in page}
    releases = {release['tag_name']: release for page in json.loads(
        gh('api', '--paginate', '--slurp', f'repos/{repository}/releases?per_page=100')) for release in page}
    with tempfile.TemporaryDirectory() as temporary:
        output = Path(temporary)
        paths = []
        for slug, group in prepare(artifacts, output, repository).items():
            if release_plugin(slug, group, repository, commit, tags, releases):
                paths.extend(item.relative for item in group)
        publish_branch(output, paths, commit)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('artifacts', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Plugin publication belongs to the protected release workflow.')
    publish(args.artifacts)


if __name__ == '__main__':
    main()
