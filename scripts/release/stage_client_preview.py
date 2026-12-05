#!/usr/bin/env python3
"""Verify and stage the installable artifacts downloaded from a client CI run."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
import shutil
import subprocess

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import (
    FLUTTER_REVISION, PREVIEW_ASSETS, artifact_identity,
)
from scripts.ekdys_tools.validation import unique_fields


def stage(downloads, output, source_revision):
    if not re.fullmatch(r'[0-9a-f]{40}', source_revision):
        raise ValueError('Invalid source revision')
    if output.exists() or output.is_symlink():
        raise ValueError('Preview staging directory already exists')
    assets = []
    for platform, name in PREVIEW_ASSETS.items():
        directory = downloads / name.split('.', 1)[0]
        receipt_path = directory / 'artifact.json'
        artifact = directory / name
        if (directory.is_symlink() or receipt_path.is_symlink() or artifact.is_symlink()
                or not receipt_path.is_file() or not artifact.is_file()):
            raise ValueError(f'Missing preview receipt or asset for {platform}')
        with receipt_path.open('rb') as source:
            receipt_bytes = source.read(4096)
        if not 0 < len(receipt_bytes) < 4096:
            raise ValueError(f'Invalid preview receipt size for {platform}')
        receipt = json.loads(receipt_bytes, object_pairs_hook=unique_fields)
        expected = artifact_identity(name, platform, source_revision)
        if (not isinstance(receipt, dict) or set(receipt) != {*expected, 'bytes', 'sha256'}
                or any(receipt[key] != value for key, value in expected.items())
                or type(receipt['bytes']) is not int or receipt['bytes'] <= 0
                or artifact.stat().st_size != receipt['bytes']
                or not isinstance(receipt['sha256'], str) or not re.fullmatch(r'[0-9a-f]{64}', receipt['sha256'])
                or receipt['development_only'] is not True or receipt['published'] is not False):
            raise ValueError(f'Preview receipt mismatch for {platform}')
        assets.append((artifact, receipt))

    checksums = ''.join(f'{receipt["sha256"]}  {artifact.name}\n' for artifact, receipt in assets)
    provenance = {
        'source_revision': source_revision,
        'flutter_revision': FLUTTER_REVISION,
        'assets': [{field: receipt[field] for field in ('platform', 'artifact', 'bytes', 'sha256')}
                   for _, receipt in assets],
    }
    output.mkdir()
    with ExitStack() as cleanup:
        cleanup.callback(output.rmdir)
        for artifact, receipt in assets:
            candidate = output / artifact.name
            with artifact.open('rb') as source, candidate.open('xb') as destination:
                cleanup.callback(candidate.unlink)
                shutil.copyfileobj(source, destination)
            if candidate.stat().st_size != receipt['bytes'] or file_sha256(candidate) != receipt['sha256']:
                raise ValueError(f'Preview asset changed while staging {artifact.name}')
        for name, content in (('SHA256SUMS', checksums),
                              ('build-provenance.json', json.dumps(provenance, indent=2) + '\n')):
            path = output / name
            with path.open('x', encoding='utf-8') as stream:
                cleanup.callback(path.unlink)
                stream.write(content)
        cleanup.pop_all()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('downloads', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    stage(args.downloads, args.output, revision)


if __name__ == '__main__':
    main()
