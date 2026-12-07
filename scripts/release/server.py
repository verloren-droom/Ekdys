"""Verify the independently published server tag and publish its archive release."""
import json
import os
import re

from scripts.release.stable import draft, gh, tagged_commit, upload_assets
from scripts.release.version import VERSION


def release_tag(tag, commit):
    if not re.fullmatch('v' + VERSION, tag) or not re.fullmatch(r'[0-9a-f]{40}', commit):
        raise ValueError('Select a stable product tag and fixed source commit.')
    if tagged_commit(tag) != commit:
        raise ValueError('The product tag no longer selects the verified source.')
    server_tag = f'server-{tag}'
    reference = f'refs/tags/{server_tag}'
    endpoint = f'repos/{os.environ["GITHUB_REPOSITORY"]}/git'

    def exists():
        refs = json.loads(gh('api', f'{endpoint}/matching-refs/tags/{server_tag}'))
        return any(ref['ref'] == reference for ref in refs)

    if not exists():
        try:
            gh('api', '--method', 'POST', f'{endpoint}/refs', '-f', f'ref={reference}', '-f', f'sha={commit}')
        except RuntimeError:
            if not exists():
                raise
    if tagged_commit(server_tag) != commit:
        raise ValueError('The server tag does not select the verified source.')
    return server_tag


def publish_archives(tag, commit, paths):
    server_tag = release_tag(tag, commit)
    upload_assets(server_tag, paths, allow_published=True)
    if draft(server_tag, allow_published=True)['draft']:
        gh('release', 'edit', server_tag, '--draft=false', '--prerelease=false', '--latest=false')
