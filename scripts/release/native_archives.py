"""Package native server and client CLI programs from a successful stable-tag build."""
import argparse
import gzip
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import re
import shutil
import tarfile
import tempfile
from zipfile import ZipFile, ZipInfo

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS
from scripts.ekdys_tools.validation import unique_fields
from scripts.release.native import NAMES, read
from scripts.release.server import publish_archives
from scripts.release.stable import gh, tagged_commit, upload_assets
from scripts.release.version import VERSION


PROGRAMS = {'Server': NAMES, 'CLI': RUNTIME_PROGRAMS}
WSL_TARGET = ('Server', 'x86_64-unknown-linux-gnu', 'reference')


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


def pack(downloads, output, tag, commit, application):
    matrix = json.loads(Path(__file__).with_name('native_targets.json').read_text())
    targets = {(item['target'], item['flavor']): item for item in matrix['include']
               if application in item.get('archives', ())}
    selected = [item['platform'] for item in targets.values()]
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
        path = output / f'ekdys-{application.lower()}-{tag[1:]}-{platform}.tar.gz'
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


def pack_windows_wsl(archives, output, tag, commit):
    application, target, flavor = WSL_TARGET
    linux = archives[WSL_TARGET]
    archive = output / f'ekdys-server-{tag[1:]}-windows-x64-wsl.zip'
    guide = ROOT / 'apps/ekdys-server/deploy/windows/README.md'
    # Keep the compressed Linux archive intact and use fixed ZIP timestamps.
    with ZipFile(archive, 'x') as package:
        package.writestr(ZipInfo('README.md'), guide.read_bytes())
        package.writestr(ZipInfo('SHA256SUMS'), f'{file_sha256(linux)}  {linux.name}\n')
        with linux.open('rb') as source, package.open(ZipInfo(linux.name), 'w') as destination:
            shutil.copyfileobj(source, destination)
    receipt = output / 'windows-wsl.json'
    receipt.write_text(json.dumps(dict(
        version=tag[1:], sourceRevision=commit, application=application, runtime='wsl2',
        target=target, flavor=flavor, artifact=archive.name, bytes=archive.stat().st_size,
        sha256=file_sha256(archive),
    ), indent=2) + '\n')
    return archive, receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('application', choices=PROGRAMS)
    parser.add_argument('downloads', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Native archive publication belongs to the protected release workflow.')
    tag, commit = select_run(os.environ['NATIVE_RUN'])
    with tempfile.TemporaryDirectory() as temporary:
        output = Path(temporary)
        archives = pack(args.downloads, output, tag, commit, args.application)
        metadata = output / f'{args.application.lower()}.json'
        metadata.write_text(json.dumps({
            'version': tag[1:],
            'sourceRevision': commit,
            'archives': [dict(application=application, target=target, flavor=flavor,
                              artifact=path.name, bytes=path.stat().st_size, sha256=file_sha256(path))
                         for (application, target, flavor), path in sorted(archives.items())],
        }, indent=2) + '\n')
        paths = [*archives.values(), metadata]
        if args.application == 'Server':
            publish_archives(tag, commit, [*paths, *pack_windows_wsl(archives, output, tag, commit)])
        else:
            upload_assets(tag, paths, allow_published=True)


if __name__ == '__main__':
    main()
