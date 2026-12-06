"""Validate a version tag against the shared product version at this checkout."""
import argparse
import json
import re
import tomllib

from scripts import ROOT


VERSION = r'(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}'


def product_version(root=ROOT):
    with (root / 'Cargo.toml').open('rb') as source:
        version = tomllib.load(source)['workspace']['package']['version']
    client = re.search(r'^version: ([^+\s]+)\+[0-9]+\s*$',
                       (root / 'apps/ekdys-client/pubspec.yaml').read_text(), re.M)
    sdk = json.loads((root / 'sdk/ts/package.json').read_text())['version']
    if not re.fullmatch(VERSION, version) or client is None or client[1] != version or sdk != version:
        raise ValueError('Client, native and SDK product versions must agree.')
    return version


def validate_tag(tag, *, preview=False):
    expected = 'v' + product_version()
    pattern = re.escape(expected) + (r'-preview\.[1-9][0-9]{0,9}' if preview else '')
    if not re.fullmatch(pattern, tag):
        raise ValueError('Release tag does not match the selected product version.')
    return expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--preview', action='store_true')
    parser.add_argument('tag')
    args = parser.parse_args()
    print(validate_tag(args.tag, preview=args.preview))


if __name__ == '__main__':
    main()
