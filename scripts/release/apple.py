"""Stage the same-tag ad-hoc macOS and unsigned iOS CI archives."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import tempfile

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import PREVIEW_ASSETS, versioned_client_asset
from scripts.release.stable import draft, find_release, gh, tagged_commit, upload_assets
from scripts.release.stage_client_preview import read_candidate
from scripts.release.version import VERSION, product_version


APPLE_SIGNING = {'macos': 'ad-hoc', 'ios': 'unsigned'}
APPLE_BUILD_JOBS = {'macos', 'ios client'}
APPLE_NOTES = ('macOS arm64 uses ad-hoc signing and has no Apple notarization. '
               'The unsigned iOS arm64 archive requires Apple signing and provisioning before device installation.')


def source_run(run_id):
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
    if run['conclusion'] != 'success':
        jobs = json.loads(gh('api', f'repos/{repository}/actions/runs/{run_id}/jobs?per_page=100'))['jobs']
        succeeded = {job['name'] for job in jobs if job['conclusion'] == 'success'}
        if not APPLE_BUILD_JOBS <= succeeded:
            raise ValueError('The selected run must build both Apple archives successfully.')
    return tag, commit


def find_tag_run():
    tag = 'v' + product_version()
    repository = os.environ['GITHUB_REPOSITORY']
    release = find_release(tag)
    if release is not None:
        archives = {versioned_client_asset(PREVIEW_ASSETS[platform], tag) for platform in APPLE_SIGNING}
        names = archives | {f'{platform}.json' for platform in APPLE_SIGNING}
        uploaded = {asset['name'] for asset in release['assets'] if asset['state'] == 'uploaded'}
        if not release['draft'] or names <= uploaded:
            return None
    runs = json.loads(gh('api', f'repos/{repository}/actions/workflows/client.yml/runs?branch={tag}&status=success'))
    candidates = [run for run in runs['workflow_runs']
                  if run['head_branch'] == tag and run['event'] in {'push', 'workflow_dispatch'}]
    if candidates:
        commit = tagged_commit(tag)
        return next((str(run['id']) for run in candidates if run['head_sha'] == commit), None)
    return None


def stage(run_id, source, downloads):
    tag, commit = source_run(run_id)
    if tag != 'v' + product_version(source):
        raise ValueError('Apple build tag does not match the product version.')
    release = draft(tag, create=True, allow_published=True)
    if not release['draft']:
        print(f'{tag} is already published.')
        return
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        paths = []
        for platform, signing in APPLE_SIGNING.items():
            asset, receipt = read_candidate(downloads / platform, platform, commit)
            published = root / versioned_client_asset(asset.name, tag)
            shutil.copyfile(asset, published)
            if file_sha256(published) != receipt['sha256']:
                raise ValueError(f'Client archive digest mismatch for {platform}.')
            public_receipt = root / f'{platform}.json'
            with public_receipt.open('x') as output:
                json.dump({**receipt, 'artifact': published.name, 'code_signing': signing,
                           'build_run': int(run_id)}, output, indent=2)
                output.write('\n')
            paths.extend((published, public_receipt))
        notes = release.get('body') or ''
        if APPLE_NOTES not in notes:
            gh('release', 'edit', tag, '--notes', (notes.strip() + '\n\n' + APPLE_NOTES).strip())
        upload_assets(tag, paths, schedule=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('select')
    publish = commands.add_parser('stage')
    publish.add_argument('source', type=Path)
    publish.add_argument('downloads', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Apple staging belongs to the protected release workflow.')
    if args.command == 'select':
        run_id = find_tag_run() if os.environ.get('DISCOVER_RUN') == 'true' else os.environ['CLIENT_RUN']
        if run_id is None:
            print('No completed build for this stable version tag.')
            return
        _, commit = source_run(run_id)
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write(f'commit={commit}\nrun={run_id}\n')
    else:
        stage(os.environ['CLIENT_RUN'], args.source, args.downloads)


if __name__ == '__main__':
    main()
