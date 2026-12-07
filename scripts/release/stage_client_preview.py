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
    CLIENT_INSTALLERS, FLUTTER_REVISION, PREVIEW_ASSETS,
    artifact_identity, verify_windows_archive, versioned_client_asset,
)
from scripts.ekdys_tools.validation import unique_fields
from scripts.release.version import product_version, validate_tag


def read_candidate(directory, platform, source_revision, *, name=None):
    name = name or PREVIEW_ASSETS[platform]
    receipt_path = directory / 'artifact.json'
    artifact = directory / name
    if (directory.is_symlink() or receipt_path.is_symlink() or artifact.is_symlink()
            or not receipt_path.is_file() or not artifact.is_file()):
        raise ValueError(f'Missing client receipt or asset for {platform}')
    with receipt_path.open('rb') as source:
        receipt_bytes = source.read(4096)
    if not 0 < len(receipt_bytes) < 4096:
        raise ValueError(f'Invalid client receipt size for {platform}')
    receipt = json.loads(receipt_bytes, object_pairs_hook=unique_fields)
    expected = artifact_identity(name, platform, source_revision)
    if (not isinstance(receipt, dict) or set(receipt) != {*expected, 'bytes', 'sha256'}
            or any(receipt[key] != value for key, value in expected.items())
            or type(receipt['bytes']) is not int or receipt['bytes'] <= 0
            or artifact.stat().st_size != receipt['bytes']
            or not isinstance(receipt['sha256'], str) or not re.fullmatch(r'[0-9a-f]{64}', receipt['sha256'])
            or receipt['development_only'] is not True or receipt['published'] is not False):
        raise ValueError(f'Client receipt mismatch for {platform}')
    return artifact, receipt


def stage(downloads, output, source_revision, *, sdk=None, tag=None):
    if not re.fullmatch(r'[0-9a-f]{40}', source_revision):
        raise ValueError('Invalid source revision')
    if output.exists() or output.is_symlink():
        raise ValueError('Preview staging directory already exists')
    assets = [read_candidate(downloads / name.split('.', 1)[0], platform, source_revision)
              for platform, name in PREVIEW_ASSETS.items()]
    for platform, name in CLIENT_INSTALLERS.items():
        directory = downloads / PREVIEW_ASSETS[platform].removesuffix('.zip') / 'installer'
        assets.append(read_candidate(directory, platform, source_revision, name=name))
    if tag is not None:
        validate_tag(tag, preview=True)
        assets = [(artifact, {**receipt, 'artifact': versioned_client_asset(artifact.name, tag)})
                  for artifact, receipt in assets]

    if sdk is not None:
        name = f'ekdys-plugin-sdk-{product_version()}.tgz'
        artifact = sdk / name
        receipt_path = sdk / 'artifact.json'
        if (artifact.is_symlink() or receipt_path.is_symlink() or not artifact.is_file()
                or not receipt_path.is_file() or receipt_path.stat().st_size > 4096):
            raise ValueError('Missing SDK archive or receipt')
        receipt = json.loads(receipt_path.read_text(), object_pairs_hook=unique_fields)
        if (set(receipt) != {'platform', 'artifact', 'source_revision', 'bytes', 'sha256'}
                or receipt['platform'] != 'typescript' or receipt['artifact'] != name
                or receipt['source_revision'] != source_revision
                or type(receipt['bytes']) is not int or not 0 < receipt['bytes'] <= 4 * 1024 * 1024
                or artifact.stat().st_size != receipt['bytes']
                or not re.fullmatch(r'[0-9a-f]{64}', receipt['sha256'])):
            raise ValueError('SDK archive receipt mismatch')
        assets.append((artifact, receipt))

    checksums = ''.join(f'{receipt["sha256"]}  {receipt["artifact"]}\n' for _, receipt in assets)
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
            candidate = output / receipt['artifact']
            with artifact.open('rb') as source, candidate.open('xb') as destination:
                cleanup.callback(candidate.unlink)
                shutil.copyfileobj(source, destination)
            if candidate.stat().st_size != receipt['bytes'] or file_sha256(candidate) != receipt['sha256']:
                raise ValueError(f'Preview asset changed while staging {artifact.name}')
            if receipt['platform'] == 'windows' and candidate.suffix == '.zip':
                verify_windows_archive(candidate)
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
    parser.add_argument('--sdk', type=Path)
    parser.add_argument('--tag')
    args = parser.parse_args()
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    stage(args.downloads, args.output, revision, sdk=args.sdk, tag=args.tag)


if __name__ == '__main__':
    main()
