"""Publish verified first-party plugin archives on GitHub Releases."""
import argparse
from collections import defaultdict
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import subprocess

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.plugin_archive import MANIFEST_BYTES, SOURCE_BYTES, package_sha256, read_file
from scripts.ekdys_tools.validation import unique_fields
from scripts.release.stable import gh
from scripts.release.version import VERSION


PACKAGE_PATH = re.compile(r'([a-z0-9]+(?:-[a-z0-9]+)*)/dist/(client|server)')


@dataclass(frozen=True)
class Package:
    role: str
    version: str
    archive: Path


def manifest(raw):
    return json.loads(raw, object_pairs_hook=unique_fields)


def project_identity(project, repository):
    name = project['name']
    version = project['version']
    location = project['repository']
    if isinstance(location, dict):
        location = location['url']
    url, separator, selector = location.removeprefix('git+').partition('#release=')
    slug = selector if separator else name.rsplit('.', 1)[-1]
    author = project.get('author', '')
    name_only = author['name'] if isinstance(author, dict) else re.split(r'[<(]', author, maxsplit=1)[0]
    byline = name_only.strip()
    if (url.removesuffix('.git') != f'https://github.com/{repository}'
            or not re.fullmatch(r'[a-z0-9]+(?:-[a-z0-9]+)*', slug)
            or not re.fullmatch(VERSION, version)):
        raise ValueError('Invalid first-party plugin release source.')
    return slug, dict(name=name, version=version,
                      author=byline if byline and not re.search(r'\S@\S|://', byline) else None,
                      description=project.get('description') or None, repository=f'https://github.com/{repository}#release={slug}')


def verify_target(directory, identity, role, archive):
    raw = read_file(directory / 'plugin.json', MANIFEST_BYTES)
    built = manifest(raw)
    if any(built.get(key) != value for key, value in dict(identity, target=role, main='plugin.js').items()):
        raise ValueError(f'Built plugin identity differs from its project for {archive.name}.')
    source = read_file(directory / 'plugin.js', SOURCE_BYTES)
    digest = package_sha256(raw, source)
    # The CLI checked the archive, including its resource table, in the read-only job.
    report = manifest(read_file(archive.with_name(archive.name + '.inspect.json'), 4096))
    archive_digest = file_sha256(archive)
    navigation = next((item for item in built.get('contributions', []) if item['type'] == 'ui.navigation'), {})
    package_bytes = len(raw) + len(source) + sum(item['bytes'] for item in built.get('resources', []))
    if report != dict(name=identity['name'], version=identity['version'], sha256=digest,
                      archiveSha256=archive_digest, packageBytes=package_bytes,
                      navigationLabel=navigation.get('label'), navigationLabels=navigation.get('labels') or None):
        raise ValueError(f'Plugin fingerprint mismatch for {archive.name}.')
    return dict(target=role, asset=archive.name, packageSha256=digest, archiveSha256=archive_digest)


def prepare(artifacts, repository):
    """Bind the SDK's exact Release files to the checkout and CLI results."""
    projects = defaultdict(list)
    for entry in (ROOT / 'plugins/packages.txt').read_text().splitlines():
        match = PACKAGE_PATH.fullmatch(entry)
        if match is None:
            raise ValueError('Invalid first-party plugin package path.')
        name, role = match.groups()
        if role in projects[name]:
            raise ValueError('Duplicate plugin target.')
        projects[name].append(role)
    if not projects:
        raise ValueError('Empty plugin package selection.')

    packages = {}
    for name, roles in projects.items():
        project = manifest((ROOT / 'plugins' / name / 'package.json').read_bytes())
        slug, identity = project_identity(project, repository)
        if slug in packages:
            raise ValueError(f'Duplicate release selector: {slug}.')
        version = identity['version']
        dist = artifacts / 'plugins' / name / 'dist'
        attachments = dist / 'release'
        receipts = []
        packages[slug] = []
        for role in sorted(roles):
            archive = attachments / f'{slug}-{role}-v{version}.tar.gz'
            receipts.append(verify_target(dist / role, identity, role, archive))
            packages[slug].append(Package(role, version, archive))
        checksums = manifest(read_file(attachments / 'checksums.json', 4096))
        if checksums != dict(plugin=slug, version=version, packages=receipts):
            raise ValueError(f'Plugin checksums mismatch for {slug}.')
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
    for slug, group in prepare(artifacts, repository).items():
        release_plugin(slug, group, repository, commit, tags, releases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('artifacts', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Plugin publication belongs to the protected release workflow.')
    publish(args.artifacts)


if __name__ == '__main__':
    main()
