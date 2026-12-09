"""Stage Apple archives and unsigned desktop client previews."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import tempfile

from scripts.ekdys_tools.client_artifacts import preview_artifact_name
from scripts.ekdys_tools.checksums import file_sha256
from scripts.release.stable import (
    client_assets, draft, gh, tagged_commit, upload_assets,
)
from scripts.release.stage_client_preview import read_candidate
from scripts.release.version import VERSION, product_version, validate_tag


APPLE_SIGNING = {'macos': 'ad-hoc', 'ios': 'unsigned'}
APPLE_BUILD_JOBS = {'macos', 'ios client'}


def source_run(run_id, required_jobs=APPLE_BUILD_JOBS):
    if not re.fullmatch(r'[1-9][0-9]{0,19}', run_id):
        raise ValueError('Select a positive client build run ID.')
    repository = os.environ['GITHUB_REPOSITORY']
    run = json.loads(gh('api', f'repos/{repository}/actions/runs/{run_id}'))
    tag, commit = run['head_branch'], run['head_sha']
    if (run['path'].split('@', 1)[0] != '.github/workflows/client.yml'
            or run['head_repository']['full_name'] != repository
            or run['event'] not in {'push', 'workflow_dispatch'} or run['status'] != 'completed'
            or not re.fullmatch('v' + VERSION, tag or '') or not re.fullmatch(r'[0-9a-f]{40}', commit)
            or tagged_commit(tag) != commit):
        raise ValueError('Select a completed client build for this repository and an unchanged stable tag.')
    # An overall success can include skipped platform jobs.
    jobs = json.loads(gh('api', f'repos/{repository}/actions/runs/{run_id}/jobs?per_page=100'))['jobs']
    succeeded = {job['name'] for job in jobs if job['conclusion'] == 'success'}
    if not required_jobs <= succeeded:
        raise ValueError('The selected run must build the requested client archives successfully.')
    return tag, commit


def windows_signing_source(run_id, expected_tag, expected_commit):
    tag, commit = source_run(run_id, {'windows client'})
    if (tag, commit) != (expected_tag, expected_commit):
        raise ValueError('Windows signing requires the build for the selected stable tag and commit.')
    return commit


def stage(run_id, source, downloads):
    tag, commit = source_run(run_id)
    if tag != 'v' + product_version(source):
        raise ValueError('Apple build tag does not match the product version.')
    release = draft(tag, create=True, allow_published=True)
    if not release['draft']:
        print(f'{tag} is already published.')
        return
    with tempfile.TemporaryDirectory() as temporary:
        paths = [path for platform, signing in APPLE_SIGNING.items()
                 for path in stage_archive(run_id, downloads / platform, Path(temporary),
                                          tag, commit, platform, signing)]
        upload_assets(tag, paths, schedule=True)


def stage_archive(run_id, directory, root, tag, commit, platform, signing):
    asset, receipt = read_candidate(directory, platform, commit)
    name, receipt_name = client_assets(platform, tag)
    published = root / name
    shutil.copyfile(asset, published)
    if file_sha256(published) != receipt['sha256']:
        raise ValueError(f'Client archive digest mismatch for {platform}.')
    public_receipt = root / receipt_name
    with public_receipt.open('x', encoding='utf-8') as output:
        json.dump({**receipt, 'artifact': name, 'code_signing': signing,
                   'build_run': int(run_id)}, output, indent=2)
        output.write('\n')
    return published, public_receipt


def stage_preview(run_id, downloads, platform):
    tag, commit = source_run(run_id, {f'{platform} client'})
    with tempfile.TemporaryDirectory() as temporary:
        paths = stage_archive(run_id, downloads, Path(temporary), tag, commit, platform, 'unsigned')
        upload_assets(tag, paths, schedule=True, allow_published=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('select')
    commands.add_parser('select-windows-signing')
    publish = commands.add_parser('stage')
    publish.add_argument('source', type=Path)
    publish.add_argument('downloads', type=Path)
    preview = commands.add_parser('stage-preview')
    preview.add_argument('platform', choices=('linux', 'windows'))
    preview.add_argument('downloads', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Client archive staging belongs to the protected release workflow.')
    run_id = os.environ['CLIENT_RUN']
    if args.command == 'select':
        _, commit = source_run(run_id)
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write(f'commit={commit}\n')
    elif args.command == 'select-windows-signing':
        if os.environ.get('GITHUB_REF_TYPE') != 'tag':
            parser.error('Windows signing requires a selected stable tag.')
        tag = validate_tag(os.environ['GITHUB_REF_NAME'])
        commit = windows_signing_source(run_id, tag, os.environ['GITHUB_SHA'])
        with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as output:
            output.write(f'commit={commit}\nartifact={preview_artifact_name("windows")}\n')
    elif args.command == 'stage':
        stage(run_id, args.source, args.downloads)
    else:
        stage_preview(run_id, args.downloads, args.platform)


if __name__ == '__main__':
    main()
