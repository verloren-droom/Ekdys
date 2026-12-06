#!/usr/bin/env python3
"""Build and verify a release-signed Ekdys APK for direct distribution."""
import argparse
import getpass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import warnings
from zipfile import ZipFile

from scripts import ROOT
from scripts.checks.client import APP, EVIDENCE
from scripts.ekdys_tools.android_runtime import ABI, android_toolchain, verify_runtime
from scripts.ekdys_tools.client_artifacts import FLUTTER_REVISION
from scripts.ekdys_tools.checksums import file_sha256


def run(*command, capture=False, secret=None, timeout=120):
    return subprocess.run(command, cwd=ROOT, check=True, timeout=timeout,
                          stdin=subprocess.DEVNULL if secret is None else None, input=secret,
                          stdout=subprocess.PIPE if capture else None).stdout


def verify_apk(apk, sdk, readelf, expected_signer, runtime, work):
    run(sdk / 'zipalign', '-c', '-P', '16', '4', apk)
    signature = run(sdk / 'apksigner', 'verify', '--verbose', '--print-certs', apk, capture=True).decode()
    signers = re.findall(r'^Signer #\d+ certificate SHA-256 digest: ([\da-f]{64})$', signature, re.M | re.I)
    if [fingerprint.lower() for fingerprint in signers] != [expected_signer]:
        raise ValueError('The final APK does not use exactly the expected release signing certificate.')
    if re.search(r'^Signer #\d+ certificate DN: .*\bCN=Android Debug(?:,|$)', signature, re.M):
        raise ValueError('The Android debug signing certificate cannot be used for a release APK.')
    if not re.search(r'^Verified using v2 scheme .*: true$', signature, re.M):
        raise ValueError('The final APK is missing its APK Signature Scheme v2 signature.')

    manifest = run(sdk / 'aapt2', 'dump', 'badging', apk, capture=True).decode()
    package = re.search(r"^package: name='([^']+)' versionCode='(\d+)' versionName='([^']+)'", manifest, re.M)
    config = (APP / 'android/app/build.gradle.kts').read_text()
    expected_id = re.search(r'^\s*applicationId = "([^"]+)"\s*$', config, re.M)[1]
    version = re.search(r'^version: (\d+\.\d+\.\d+)\+(\d+)\s*$', (APP / 'pubspec.yaml').read_text(), re.M)
    if not package or package.groups() != (expected_id, str(max(1, int(version[2]))), version[1]):
        raise ValueError('The final APK has unexpected package or version metadata.')
    if 'application-debuggable' in manifest or not re.search(rf"^native-code: '{ABI}'\s*$", manifest, re.M):
        raise ValueError(f'Expected a non-debuggable APK with only {ABI} libraries.')

    verify_runtime(apk, runtime)
    with ZipFile(apk) as archive:
        entries = archive.namelist()
        if len(entries) != len(set(entries)) or archive.testzip() is not None:
            raise ValueError('The signed APK contains duplicate or damaged files.')
        native = [member for member in entries if member.startswith('lib/') and member.endswith('.so')]
        if not {f'lib/{ABI}/libapp.so', f'lib/{ABI}/libflutter.so'}.issubset(native):
            raise ValueError('The signed APK is missing the Flutter application or engine.')
        for member in native:
            if not member.startswith(f'lib/{ABI}/'):
                raise ValueError(f'The signed APK includes an unexpected library: {member}.')
            local = work / 'elf-check'
            with archive.open(member) as source, local.open('wb') as target:
                shutil.copyfileobj(source, target)
            elf = run(readelf, '-h', '-lW', local, capture=True).decode()
            if not re.search(r'^\s*Machine:\s+AArch64$', elf, re.M):
                raise ValueError(f'{member} is not an AArch64 executable object.')
            alignments = [int(line.split()[-1], 16) for line in elf.splitlines() if line.lstrip().startswith('LOAD ')]
            if not alignments or min(alignments) < 16384:
                raise ValueError(f'{member} does not support 16 KiB memory pages.')
    return {'application_id': package[1], 'version_code': int(package[2]), 'version': package[3]}


def load_candidate(directory, destination, revision=None):
    source = directory / 'unsigned.apk'
    receipt = directory / 'candidate.json'
    if any(path.is_symlink() or not path.is_file() for path in (source, receipt)):
        raise ValueError('The unsigned APK or its build receipt is missing.')
    build = json.loads(receipt.read_text())
    if revision is None:
        revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    if (not isinstance(build, dict) or set(build) != {'artifact', 'source_revision', 'flutter_revision', 'bytes', 'sha256', 'runtime'}
            or build['artifact'] != source.name or build['source_revision'] != revision
            or build['flutter_revision'] != FLUTTER_REVISION
            or type(build['bytes']) is not int or build['bytes'] <= 0
            or not isinstance(build['sha256'], str) or not re.fullmatch(r'[a-f0-9]{64}', build['sha256'])):
        raise ValueError('The unsigned APK receipt does not select this build.')
    runtime = build['runtime']
    if (not isinstance(runtime, dict)
            or set(runtime) != {'ekdys-cli', 'ekdys-worker', 'account-transport'}
            or any(not isinstance(digest, str) or not re.fullmatch(r'[a-f0-9]{64}', digest) for digest in runtime.values())):
        raise ValueError('The unsigned APK receipt does not select this build.')
    shutil.copyfile(source, destination)
    if destination.stat().st_size != build['bytes'] or file_sha256(destination) != build['sha256']:
        raise ValueError('The unsigned APK differs from its build receipt.')
    verify_runtime(destination, runtime)
    return build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--flutter', type=Path)
    parser.add_argument('--ndk', type=Path)
    parser.add_argument('--candidate-dir', type=Path, help='Sign a verified unsigned CI candidate from this revision')
    parser.add_argument('--source-revision', help='Expected Git commit for a verified CI candidate')
    parser.add_argument('--readelf', type=Path, help='ELF inspection tool for a prebuilt candidate')
    parser.add_argument('--build-tools', type=Path, required=True, help='Android SDK Build Tools 35.0.0 or newer')
    parser.add_argument('--keystore', type=Path, required=True, help='Release PKCS#12 keystore')
    parser.add_argument('--alias', required=True)
    parser.add_argument('--certificate-sha256', required=True, help='Expected public certificate fingerprint')
    parser.add_argument('--output', type=Path, required=True, help='New directory for the verified APK and receipts')
    parser.add_argument('--password-stdin', action='store_true', help='Read one PKCS#12 password line from a private pipe')
    parser.add_argument('--pub-cache', type=Path)
    parser.add_argument('--pub-hosted-url')
    parser.add_argument('--offline', action='store_true', help='Use cached Flutter and Cargo dependencies')
    args = parser.parse_args()
    if args.candidate_dir:
        if not args.readelf or args.flutter or args.ndk or args.pub_cache or args.pub_hosted_url or args.offline:
            parser.error('--candidate-dir requires --readelf and no build options')
        if args.source_revision is not None and not re.fullmatch(r'[0-9a-f]{40}', args.source_revision):
            parser.error('--source-revision must be a complete Git commit SHA')
    elif not args.flutter or not args.ndk or args.readelf or args.source_revision:
        parser.error('A local build requires --flutter and --ndk')
    if sys.platform not in ('darwin', 'linux'):
        parser.error('The Android ARM64 runtime build requires macOS or Linux.')
    fingerprint = args.certificate_sha256.replace(':', '').lower()
    if not re.fullmatch(r'[a-f0-9]{64}', fingerprint):
        parser.error('--certificate-sha256 must be a SHA-256 certificate fingerprint.')
    import fcntl

    sdk, keystore = (path.expanduser().resolve(strict=True) for path in (args.build_tools, args.keystore))
    flutter = args.flutter.expanduser().resolve(strict=True) if args.flutter else None
    ndk = args.ndk.expanduser().resolve(strict=True) if args.ndk else None
    readelf = args.readelf.resolve(strict=True) if args.readelf else android_toolchain(ndk) / 'llvm-readelf'
    for tool in (readelf, *(sdk / name for name in ('apksigner', 'zipalign', 'aapt2')), *([flutter] if flutter else [])):
        if not tool.is_file() or not os.access(tool, os.X_OK):
            raise ValueError(f'Missing executable: {tool}')
    output = args.output.expanduser().absolute()
    if output.exists():
        raise ValueError(f'Output directory already exists: {output}')

    with tempfile.TemporaryDirectory(prefix='.ekdys-android-', dir=output.parent.resolve(strict=True)) as directory:
        work = Path(directory)
        candidate = work / 'unsigned.apk'
        if args.candidate_dir:
            build = load_candidate(args.candidate_dir.resolve(strict=True), candidate, args.source_revision)
        else:
            builder = [sys.executable, '-m', 'scripts.checks.client']
            options = ['--flutter', flutter]
            if args.pub_cache:
                options += ['--pub-cache', args.pub_cache.expanduser().resolve()]
            if args.pub_hosted_url:
                options += ['--pub-hosted-url', args.pub_hosted_url]
            if args.offline:
                options += ['--offline']
            EVIDENCE.mkdir(parents=True, exist_ok=True)
            with (EVIDENCE / 'android-signing.lock').open('a') as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                run(*builder, 'prepare', *options, timeout=240)
                run(*builder, 'android', '--android-unsigned', '--ndk', ndk, *options, timeout=1860)
                build = json.loads((EVIDENCE / 'android-package.json').read_text())
                shutil.copyfile(ROOT / build['apk'], candidate)
                if file_sha256(candidate) != build['sha256']:
                    raise ValueError('The Android candidate changed before signing.')
        aligned = work / 'aligned.apk'
        run(sdk / 'zipalign', '-P', '16', '-f', '4', candidate, aligned)
        if args.password_stdin:
            password = sys.stdin.buffer.readline(4097).rstrip(b'\r\n')
        else:
            with warnings.catch_warnings():
                warnings.simplefilter('error', getpass.GetPassWarning)
                password = getpass.getpass('Release PKCS#12 password: ').encode()
        if not password or len(password) > 4096 or b'\r' in password or b'\n' in password:
            raise ValueError('Supply one non-empty keystore password line.')
        result = work / 'release'
        result.mkdir()
        apk = result / 'Ekdys-android-arm64.apk'
        run(sdk / 'apksigner', 'sign', '--ks', keystore, '--ks-type', 'PKCS12', '--ks-key-alias', args.alias,
            '--ks-pass', 'stdin', '--key-pass', 'stdin', '--v4-signing-enabled', 'false', '--out', apk,
            aligned, secret=b'\n'.join((password, password, b'')))
        del password
        metadata = verify_apk(apk, sdk, readelf, fingerprint, build['runtime'], work)
        digest = file_sha256(apk)
        receipt = {**metadata, 'artifact': apk.name, 'abi': ABI, 'bytes': apk.stat().st_size, 'sha256': digest,
                   'certificate_sha256': fingerprint, 'runtime': build['runtime']}
        if args.candidate_dir:
            receipt.update(source_revision=build['source_revision'], flutter_revision=build['flutter_revision'])
        (result / 'SHA256SUMS').write_text(f'{digest}  {apk.name}\n')
        (result / 'package.json').write_text(json.dumps(receipt, indent=2) + '\n')
        result.rename(output)
    print(output / apk.name)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, RuntimeError, getpass.GetPassWarning, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from None
