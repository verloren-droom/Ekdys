"""Retry a failed push check only when GitHub could not assign a hosted runner."""
import json
import os
from pathlib import Path
import subprocess
from urllib.parse import quote


def retryable(run, branch, retries, get):
    if (run['path'] not in ('.github/workflows/ci.yml', '.github/workflows/client.yml')
            or run['event'] != 'push' or run['head_branch'] != branch
            or run['conclusion'] != 'failure' or run['run_attempt'] > retries):
        return False

    path = f"actions/runs/{run['id']}"
    page = get(f"{path}/attempts/{run['run_attempt']}/jobs?per_page=100")
    if page['total_count'] != len(page['jobs']):
        return False
    # rerun-failed-jobs would also repeat a real test failure in a mixed run.
    missed = False
    for job in page['jobs']:
        if job['conclusion'] in ('success', 'skipped'):
            continue
        if job['conclusion'] != 'cancelled' or job['runner_id'] or job['steps']:
            return False
        notes = get(f"check-runs/{job['id']}/annotations")
        messages = [note['message'] for note in notes]
        if not (any('not acquired by Runner of type hosted' in message for message in messages)
                and any('capacity constraints' in message for message in messages)):
            return False
        missed = True
    if not missed:
        return False

    # A manual retry or newer push may have arrived while we read the annotations.
    latest = get(path)
    return (latest['run_attempt'] == run['run_attempt'] and latest['status'] == 'completed'
            and latest['conclusion'] == 'failure'
            and get(f'git/ref/heads/{quote(branch)}')['object']['sha'] == run['head_sha'])


def main():
    event = json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_text(encoding='utf-8'))
    run = event['workflow_run']
    base = f"repos/{os.environ['GITHUB_REPOSITORY']}/"

    def get(path):
        return json.loads(subprocess.check_output(['gh', 'api', base + path]))

    if retryable(run, event['repository']['default_branch'], int(os.environ['EKDYS_RUNNER_RETRIES']), get):
        subprocess.run(['gh', 'api', '--method', 'POST', base + f"actions/runs/{run['id']}/rerun-failed-jobs"],
                       check=True)
        print('Requested another runner for the unstarted checks.')
    else:
        print('No automatic retry for this run.')


if __name__ == '__main__':
    main()
