"""Generate public client metadata from the build's actual version sources."""
import json
import os
from pathlib import Path
import re

from scripts.ekdys_tools.checksums import file_sha256


RUNTIME_PROGRAMS = ('ekdys-cli', 'ekdys-worker')


def runtime_digests(directory: Path, suffix=''):
    return {name: file_sha256(directory / (name + suffix)) for name in RUNTIME_PROGRAMS}


def write_client_metadata(app: Path, cli_info=None, *, client_target=None, runtime=None, destination=None):
    match = re.search(r'^version: (\d+\.\d+\.\d+)\+(\d+)\s*$',
                      (app / 'pubspec.yaml').read_text(), re.MULTILINE)
    if not match:
        raise ValueError('Client version must include a numeric build number')
    if cli_info is not None and (set(cli_info) != {'version', 'target', 'flavor'}
                                or any(not isinstance(value, str) or len(value) > 128
                                       for value in cli_info.values())):
        raise ValueError('Invalid CLI build information')
    if cli_info is not None:
        if runtime is None or set(runtime) != set(RUNTIME_PROGRAMS):
            raise ValueError('Missing CLI runtime digests')
        cli_info = {**cli_info, 'sha256': runtime}
    value = {'client': {'version': match[1], 'build': match[2],
                        'target': client_target or (cli_info or {}).get('target')}, 'cli': cli_info}
    if os.environ.get('GITHUB_REF_TYPE') == 'tag':
        tag = os.environ.get('GITHUB_REF_NAME', '')
        preview = re.fullmatch(r'v' + re.escape(match[1]) + r'-preview\.([1-9][0-9]{0,9})', tag)
        if preview:
            value['client']['preview'] = int(preview[1])
    path = destination or app / 'assets/build-info.json'
    source = json.dumps(value, indent=2) + '\n'
    if not path.exists() or path.read_text() != source:
        path.write_text(source)
