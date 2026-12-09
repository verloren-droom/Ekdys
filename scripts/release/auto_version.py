"""Create a version tag and draft after the current default-branch commit passes CI."""
import argparse
import json
import os
import re
import subprocess
from urllib.parse import quote, urlencode

from scripts import ROOT
from scripts.release.stable import default_branch, draft, gh
from scripts.release.notes import release_notes
from scripts.release.version import VERSION, product_version


CHECKS = {'.github/workflows/ci.yml', '.github/workflows/client.yml', '.github/workflows/docs.yml'}
WORKFLOWS = {
    'client.yml': (),
    'delivery.yml': ('-f', 'operation=candidate'),
    'client-android-release.yml': (),
}


def new_version(tags, version):
    published = [tuple(map(int, tag[1:].split('.'))) for tag in tags if re.fullmatch('v' + VERSION, tag)]
    return not published or tuple(map(int, version.split('.'))) > max(published)


def plan(*, allow_existing=False):
    repository = os.environ['GITHUB_REPOSITORY']
    branch = default_branch()
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    remote = json.loads(gh('api', f'repos/{repository}/git/ref/heads/{quote(branch)}'))['object']['sha']
    if commit != remote:
        return None
    pages = json.loads(gh('api', '--paginate', '--slurp', f'repos/{repository}/tags?per_page=100'))
    tags = {item['name']: item['commit']['sha'] for page in pages for item in page}
    version = product_version()
    tag = 'v' + version
    exists = tag in tags
    other_tags = (name for name in tags if name != tag)
    if not new_version(other_tags, version) or (exists and (not allow_existing or tags[tag] != commit)):
        return None
    query = urlencode(dict(head_sha=commit, event='push', branch=branch, per_page=100))
    runs = json.loads(gh('api', '--paginate', '--slurp', f'repos/{repository}/actions/runs?{query}'))
    latest = {}
    for page in runs:
        for run in page['workflow_runs']:
            path = run['path'].split('@', 1)[0]
            if path in CHECKS and run['head_sha'] == commit and run['head_branch'] == branch:
                if path not in latest or run['id'] > latest[path]['id']:
                    latest[path] = run
    if set(latest) != CHECKS or any(run['conclusion'] != 'success' for run in latest.values()):
        print('Waiting for all required default-branch checks.')
        return None
    return tag, commit, exists


def publish_version():
    selected = plan(allow_existing=True)
    if selected is None:
        return
    tag, commit, exists = selected
    release_notes(tag)
    repository = os.environ['GITHUB_REPOSITORY']
    # A create-only ref cannot rewrite a previously published version.
    if not exists:
        gh('api', '--method', 'POST', f'repos/{repository}/git/refs', '-f', f'ref=refs/tags/{tag}', '-f', f'sha={commit}')
    release = draft(tag, create=True, allow_published=True)
    if not release['draft']:
        return
    # A tag created with GITHUB_TOKEN does not generate push workflow events.
    # Reconcile previous dispatches before resuming a partially completed publication.
    for workflow, inputs in WORKFLOWS.items():
        runs = json.loads(gh('api', '--paginate', '--slurp',
                            f'repos/{repository}/actions/workflows/{workflow}/runs?head_sha={commit}&branch={tag}&per_page=100'))
        if not any(run['head_branch'] == tag and run['head_sha'] == commit
                   for page in runs for run in page['workflow_runs']):
            gh('workflow', 'run', workflow, '--ref', tag, *inputs)
    print(f'Release draft and build workflows are ready for {tag}.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=('plan', 'publish'))
    args = parser.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        parser.error('This operation belongs to the protected version workflow.')
    if args.command == 'publish':
        publish_version()
    else:
        selected = plan(allow_existing=int(os.environ.get('GITHUB_RUN_ATTEMPT', '1')) > 1)
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write(f'create={"true" if selected else "false"}\n')


if __name__ == '__main__':
    main()
