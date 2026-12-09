"""Select a successful Android candidate job and stage its verified signed APK."""
import argparse
import json
import os
from pathlib import Path
import re

from scripts.release.stable import default_branch, draft, gh, stage_android, tagged_commit
from scripts.release.version import VERSION, validate_tag


def select(run_id, rebuild_version=None):
    if not re.fullmatch(r'[1-9][0-9]{0,19}', run_id):
        raise ValueError('Select a positive Android candidate run ID.')
    repository = os.environ['GITHUB_REPOSITORY']
    endpoint = f'repos/{repository}/actions/runs/{run_id}'
    run = json.loads(gh('api', endpoint))
    commit = run['head_sha']
    if (run['path'].split('@', 1)[0] != '.github/workflows/client-android-release.yml'
            or run['head_repository']['full_name'] != repository
            or run['event'] not in {'push', 'workflow_dispatch'} or run['status'] != 'completed'
            or not re.fullmatch(r'[0-9a-f]{40}', commit)):
        raise ValueError('Select an Android candidate run for the current stable tag revision.')
    if rebuild_version:
        tag = validate_tag(rebuild_version)
        branch = default_branch()
        if (os.environ.get('GITHUB_EVENT_NAME') != 'workflow_dispatch'
                or os.environ.get('GITHUB_REF') != f'refs/heads/{branch}'
                or run['event'] != 'workflow_dispatch' or run['head_branch'] != branch
                or os.environ.get('GITHUB_SHA') != commit
                or draft(tag, allow_published=True)['draft']):
            raise ValueError('Select a manual Android rebuild on the same default-branch revision for a published stable version.')
    else:
        tag = run['head_branch']
        if not re.fullmatch('v' + VERSION, tag or '') or tagged_commit(tag) != commit:
            raise ValueError('Select an Android candidate run for the current stable tag revision.')
    jobs = json.loads(gh('api', f'{endpoint}/jobs?per_page=100'))['jobs']
    if not any(job['name'].split(' / ')[-1] == 'candidate' and job['conclusion'] == 'success' for job in jobs):
        raise ValueError('The selected Android candidate job did not succeed.')
    return tag, commit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', nargs='?', type=Path)
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('Android publication belongs to the protected release workflow.')
    rebuild_version = os.environ.get('REBUILD_VERSION')
    if args.directory and rebuild_version:
        parser.error('A same-version rebuild produces a signed CI artifact for review.')
    selected = select(os.environ['ANDROID_CANDIDATE_RUN'], rebuild_version)
    if args.directory:
        stage_android(args.directory, selection=selected)
    else:
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write(f'tag={selected[0]}\ncommit={selected[1]}\n')


if __name__ == '__main__':
    main()
