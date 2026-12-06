"""Package native server and client CLI programs from a successful stable-tag build."""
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

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS
from scripts.ekdys_tools.validation import unique_fields
from scripts.release.native import NAMES, read
from scripts.release.stable import draft, gh, tagged_commit, upload_assets
from scripts.release.version import VERSION


PROGRAMS = {'Server': NAMES, 'CLI': RUNTIME_PROGRAMS}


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
    targets = {(item['target'], item['flavor']): item for item in matrix['include'] if item.get('archives')}
    selected = [(application, item['platform']) for item in targets.values() for application in item['archives']]
    if not selected or len(set(selected)) != len(selected):
        raise ValueError('Select one build for each published application, platform and architecture.')
    archives = {}
    seen = set()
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
        if (target in seen or record['format'] != 1 or record['version'] != tag[1:]
                or record['sourceRevision'] != commit or names != list(NAMES)
                or any(type(entry['bytes']) is not int or not 0 < entry['bytes'] <= 64 * 1024**2 for entry in files)
                or sum(entry['bytes'] for entry in files) > 128 * 1024**2):
            raise ValueError(f'Native candidate metadata does not match {tag}: {candidate.name}')
        configuration = targets[target]
        platform = configuration['platform']
        if not re.fullmatch(r'[a-z0-9]+-[a-z0-9]+', platform):
            raise ValueError('Invalid native archive platform and architecture.')
        for application in configuration['archives']:
            path = output / f'Ekdys-{application}-{tag[1:]}-{platform}.tar.gz'
            write_archive(path, candidate, files, PROGRAMS[application], raw if application == 'Server' else None)
            archives[(application, *target)] = path
        seen.add(target)
    if seen != targets.keys():
        raise ValueError('The selected run is missing a configured native build.')
    return archives


def write_archive(path, candidate, entries, programs, receipt):
    with (path.open('xb') as archive,
          gzip.GzipFile(fileobj=archive, mode='wb', filename='', mtime=0) as compressed,
          tarfile.open(fileobj=compressed, mode='w|', format=tarfile.USTAR_FORMAT) as tar):
        for entry in entries:
            name, size = entry['name'], entry['bytes']
            if name not in programs:
                continue
            data = read(candidate / name, size)
            if len(data) != size or sha256(data).hexdigest() != entry['sha256']:
                raise ValueError(f'Native candidate file differs from its receipt: {name}')
            member = tarfile.TarInfo(name)
            member.size, member.mode = size, 0o755
            tar.addfile(member, io.BytesIO(data))
        if receipt is not None:
            member = tarfile.TarInfo('release.json')
            member.size = len(receipt)
            tar.addfile(member, io.BytesIO(receipt))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('downloads', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Native archive publication belongs to the protected release workflow.')
    tag, commit = select_run(os.environ['NATIVE_RUN'])
    with tempfile.TemporaryDirectory() as temporary:
        output = Path(temporary)
        archives = pack(args.downloads, output, tag, commit)
        metadata = output / 'native.json'
        metadata.write_text(json.dumps({
            'version': tag[1:],
            'sourceRevision': commit,
            'archives': [dict(application=application, target=target, flavor=flavor,
                              artifact=path.name, bytes=path.stat().st_size, sha256=file_sha256(path))
                         for (application, target, flavor), path in sorted(archives.items())],
        }, indent=2) + '\n')
        release = draft(tag, create=True, allow_published=True)
        body = release.get('body') or ''
        for application in PROGRAMS:
            heading = f'{application} archives from verified CI (manual deployment):'
            if heading not in body:
                entries = [f'- `{path.name}`: `{flavor}` ({target})'
                           for (name, target, flavor), path in sorted(archives.items()) if name == application]
                if entries:
                    body = '\n\n'.join(filter(None, (body.strip(), '\n'.join([heading, *entries]))))
        if body != (release.get('body') or ''):
            gh('release', 'edit', tag, '--notes', body)
        upload_assets(tag, [*archives.values(), metadata], allow_published=True)


if __name__ == '__main__':
    main()
