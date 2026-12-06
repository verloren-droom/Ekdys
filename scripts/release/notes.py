"""Read the Markdown release notes for one version from the changelog."""
import argparse
from pathlib import Path
import re

from scripts import ROOT
from scripts.release.version import VERSION


def release_notes(tag, changelog=ROOT / 'CHANGELOG.md'):
    if not re.fullmatch('v' + VERSION + r'(?:-preview\.[1-9][0-9]{0,9})?', tag):
        raise ValueError('Select a product release version.')
    sections = re.split(r'^##[ \t]+(.+?)[ \t]*$', Path(changelog).read_text(encoding='utf-8'), flags=re.M)
    matches = [body.strip() for title, body in zip(sections[1::2], sections[2::2]) if title == tag]
    if len(matches) != 1 or not 0 < len(matches[0].encode()) <= 8192:
        raise ValueError(f'Provide one nonempty changelog entry for {tag} of at most 8192 bytes.')
    return matches[0] + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag')
    args = parser.parse_args()
    print(release_notes(args.tag), end='')


if __name__ == '__main__':
    main()
