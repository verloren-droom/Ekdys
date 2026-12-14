#!/usr/bin/env python3
"""Build the native account bridge, CLI and worker for the Flutter Linux or Windows bundle."""
import argparse
import os
from pathlib import Path
import subprocess
import tomllib

from scripts import ROOT
from scripts.ekdys_tools.client_artifacts import WINDOWS_TARGET
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS, runtime_digests, write_client_metadata
from scripts.ekdys_tools.rust_toolchain import pinned_channel, rust_environment


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', choices=['x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu', WINDOWS_TARGET],
                        required=True)
    parser.add_argument('--target-dir', type=Path, required=True)
    args = parser.parse_args()
    env = os.environ.copy()
    windows = args.target == WINDOWS_TARGET
    if windows != (os.name == 'nt'):
        parser.error('Windows MSVC builds require a Windows host.')
    if windows:
        toolchain = pinned_channel()
        cargo = ['rustup', 'run', toolchain, 'cargo']
        env['RUSTC'] = subprocess.check_output(['rustup', 'which', '--toolchain', toolchain, 'rustc'],
                                               cwd=ROOT, text=True, timeout=10).strip()
    else:
        env = rust_environment(env)
        cargo = [env['CARGO']]
    directory = args.target_dir.resolve()
    subprocess.run([*cargo, 'build', '--release', '--locked', '--target', args.target,
                    '--target-dir', directory, '-p', 'ekdys-desktop-bridge',
                    *[arg for name in RUNTIME_PROGRAMS for arg in ('-p', name)]],
                   cwd=ROOT, env=env, check=True)
    output = directory / args.target / 'release'
    suffix = '.exe' if windows else ''
    with (ROOT / 'Cargo.toml').open('rb') as source:
        version = tomllib.load(source)['workspace']['package']['version']
    write_client_metadata(ROOT / 'apps/ekdys-client',
                          {'version': version, 'target': args.target, 'flavor': 'reference'},
                          runtime=runtime_digests(output, suffix), destination=output / 'build-info.json')


if __name__ == '__main__':
    main()
