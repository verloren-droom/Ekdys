"""Package native server programs from a successful stable-tag build."""
import argparse
import gzip
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import re
import tarfile
import tempfile

from scripts.ekdys_tools.validation import unique_fields
from scripts.release.native import NAMES, read
from scripts.release.stable import draft, gh, tagged_commit, upload_assets
from scripts.release.version import VERSION


def select_run(run_id):
    if not re.fullmatch(r'[1-9][0-9]{0,19}', run_id):
        raise ValueError('Select a positive native build run ID.')
    repository = os.environ['GITHUB_REPOSITORY']
    run = json.loads(gh('api', f'repos/{repository}/actions/runs/{run_id}'))
    tag, commit = run['head_branch'], run['head_sha']
    if (run['path'].split('@', 1)[0] != '.github/workflows/delivery.yml'
            or run['head_repository']['full_name'] != repository
            or run['event'] not in {'push', 'workflow_dispatch'} or run['conclusion'] != 'success'
            or not re.fullmatch('v' + VERSION, tag or '') or not re.fullmatch(r'[0-9a-f]{40}', commit)
            or tagged_commit(tag) != commit):
        raise ValueError('Select a successful native build from this repository for the current stable tag revision.')
    return tag, commit


def pack(downloads, output, tag, commit):
    matrix = json.loads(Path(__file__).with_name('native_targets.json').read_text())
    targets = {(item['target'], item['flavor']): item['archive']
               for item in matrix['include'] if 'archive' in item}
    if not targets or len(set(targets.values())) != len(targets):
        raise ValueError('Select one server build for each published platform and architecture.')
    archives = {}
    for candidate in sorted(downloads.glob('native-candidate-*')):
        if not candidate.is_dir() or candidate.is_symlink():
            raise ValueError('Invalid native candidate directory.')
        raw = read(candidate / 'release.json', 4096)
        record = json.loads(raw, object_pairs_hook=unique_fields)
        target = (record['target'], record['flavor'])
        if target not in targets:
            continue
        files = record['files']
        names = [entry['name'] for entry in files]
        if (target in archives or record['format'] != 1 or record['version'] != tag[1:]
                or record['sourceRevision'] != commit or names != list(NAMES)
                or any(type(entry['bytes']) is not int or not 0 < entry['bytes'] <= 64 * 1024**2 for entry in files)
                or sum(entry['bytes'] for entry in files) > 128 * 1024**2):
            raise ValueError(f'Native candidate metadata does not match {tag}: {candidate.name}')
        platform = targets[target]
        if not re.fullmatch(r'[a-z0-9]+-[a-z0-9]+', platform):
            raise ValueError('Invalid server archive platform and architecture.')
        path = output / f'Ekdys-Server-{tag[1:]}-{platform}.tar.gz'
        with (path.open('xb') as archive,
              gzip.GzipFile(fileobj=archive, mode='wb', filename='', mtime=0) as compressed,
              tarfile.open(fileobj=compressed, mode='w|', format=tarfile.USTAR_FORMAT) as tar):
            for entry in files:
                data = read(candidate / entry['name'], entry['bytes'])
                if len(data) != entry['bytes'] or sha256(data).hexdigest() != entry['sha256']:
                    raise ValueError(f"Native candidate file differs from its receipt: {entry['name']}")
                member = tarfile.TarInfo(entry['name'])
                member.size, member.mode = len(data), 0o755
                tar.addfile(member, io.BytesIO(data))
            member = tarfile.TarInfo('release.json')
            member.size = len(raw)
            tar.addfile(member, io.BytesIO(raw))
        archives[target] = path
    if archives.keys() != targets.keys():
        raise ValueError('The selected run is missing a configured server build.')
    return archives


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('downloads', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Server archive publication belongs to the protected release workflow.')
    tag, commit = select_run(os.environ['NATIVE_RUN'])
    with tempfile.TemporaryDirectory() as temporary:
        archives = pack(args.downloads, Path(temporary), tag, commit)
        release = draft(tag, create=True, allow_published=True)
        notes = 'Server archives from verified CI (manual deployment):\n' + '\n'.join(
            f'- `{path.name}`: `{flavor}` ({target})' for (target, flavor), path in sorted(archives.items())
        )
        notes += '\nThe independent native update signature is distributed separately.'
        body = release.get('body') or ''
        if notes not in body:
            gh('release', 'edit', tag, '--notes', (body.strip() + '\n\n' + notes).strip())
        upload_assets(tag, archives.values(), allow_published=True)


if __name__ == '__main__':
    main()
