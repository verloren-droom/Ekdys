#!/usr/bin/env python3
"""Build the CLI and isolated worker for the Flutter Linux bundle."""
import argparse
import os
from pathlib import Path
import subprocess
import tomllib

from scripts import ROOT
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS, runtime_digests, write_client_metadata
from scripts.ekdys_tools.rust_toolchain import rust_environment


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', choices=['x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu'], required=True)
    parser.add_argument('--target-dir', type=Path, required=True)
    args = parser.parse_args()
    env = rust_environment(os.environ)
    directory = args.target_dir.resolve()
    subprocess.run([env['CARGO'], 'build', '--release', '--locked', '--target', args.target,
                    '--target-dir', directory, *[arg for name in RUNTIME_PROGRAMS for arg in ('-p', name)]],
                   cwd=ROOT, env=env, check=True)
    output = directory / args.target / 'release'
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    write_client_metadata(ROOT / 'apps/ekdys-client',
                          {'version': version, 'target': args.target, 'flavor': 'reference'},
                          runtime=runtime_digests(output), destination=output / 'build-info.json')


if __name__ == '__main__':
    main()
