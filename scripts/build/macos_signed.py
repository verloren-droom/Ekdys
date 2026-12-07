#!/usr/bin/env python3
"""Build an Apple-signed Ekdys disk image for development or notarized distribution."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

from scripts import ROOT
from scripts.checks.client import APP, EVIDENCE, account_signing_entitlements
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import FLUTTER_REVISION, check_macos_release_assets
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS
from scripts.ekdys_tools.macos_image import build_macos_disk_image


def run(*command, capture=False, timeout=120):
    return subprocess.run(command, cwd=ROOT, check=True, timeout=timeout,
                          stdout=subprocess.PIPE if capture else None).stdout


def signing_identity(value, distribution):
    listing = run('security', 'find-identity', '-v', '-p', 'codesigning', capture=True).decode()
    kind = 'Developer ID Application' if distribution else 'Apple Development'
    identities = re.findall(r'^\s*\d+\) ([0-9A-F]{40}) "([^"\n]+)"', listing, re.MULTILINE)
    candidates = [digest for digest, name in identities
                  if name.startswith(f'{kind}: ') and (value.upper() == digest or value == name)]
    if len(candidates) != 1:
        raise ValueError(f'Select one valid {kind} identity by its fingerprint from '
                         '`security find-identity -v -p codesigning`.')
    return candidates[0]


def profile_entitlements(path, identifier, identity, distribution):
    profile = plistlib.loads(run('security', 'cms', '-D', '-i', path, capture=True))
    if not isinstance(profile, dict) or not isinstance(profile.get('Entitlements'), dict):
        raise ValueError('The macOS provisioning profile is missing its entitlements.')
    entitlements = account_signing_entitlements(profile, identifier)
    expires = profile.get('ExpirationDate')
    if not isinstance(expires, datetime) or expires.replace(tzinfo=timezone.utc) <= datetime.now(timezone.utc):
        raise ValueError('The macOS provisioning profile has expired or is missing an expiration date.')
    included = profile.get('DeveloperCertificates')
    if not isinstance(included, list) or not all(isinstance(cert, bytes) for cert in included):
        raise ValueError('The macOS provisioning profile is missing its developer certificates.')
    certificates = {hashlib.sha1(cert, usedforsecurity=False).hexdigest().upper()
                    for cert in included}
    if identity not in certificates:
        raise ValueError('The macOS provisioning profile does not include the selected signing certificate.')
    if distribution and (profile.get('ProvisionsAllDevices') is not True
                         or profile['Entitlements'].get('com.apple.security.get-task-allow')
                         or profile['Entitlements'].get('get-task-allow')):
        raise ValueError('Distribution requires a Developer ID provisioning profile.')
    return entitlements


def archive_app(app, archive):
    run('ditto', '-c', '-k', '--sequesterRsrc', '--keepParent', app, archive)


def notarize(app, work, output, credential):
    submission = work / 'submission.zip'
    archive_app(app, submission)
    command = ('xcrun', 'notarytool')
    auth = ('--keychain-profile', credential, '--output-format', 'json')
    submitted = json.loads(run(*command, 'submit', submission, *auth, capture=True, timeout=900))
    submission_id = submitted['id']
    receipt = output / 'notarization.json'
    receipt.write_text(json.dumps(submitted, indent=2) + '\n')
    print(f'Apple notarization submission: {submission_id}', flush=True)
    decision = json.loads(run(*command, 'wait', submission_id, *auth, '--timeout', '30m',
                              capture=True, timeout=1860))
    receipt.write_text(json.dumps(decision, indent=2) + '\n')
    if decision.get('id') != submission_id or decision.get('status') != 'Accepted':
        log = run(*command, 'log', submission_id, '--keychain-profile', credential, capture=True)
        (output / 'notarization-log.json').write_bytes(log)
        raise ValueError(f'Apple did not accept notarization. See {receipt}.')
    run('xcrun', 'stapler', 'staple', app)
    return submission_id


def verify_app(app, identifier, architecture, identity, profile, entitlements, distribution):
    check_macos_release_assets(path.relative_to(app).as_posix() for path in app.rglob('*'))
    contents = app / 'Contents'
    info = plistlib.loads((contents / 'Info.plist').read_bytes())
    if info['CFBundleIdentifier'] != identifier:
        raise ValueError('The archived application has a different bundle identifier.')
    for name in (info['CFBundleExecutable'], *RUNTIME_PROGRAMS):
        executable = contents / 'MacOS' / name
        if not executable.is_file() or not os.access(executable, os.X_OK):
            raise ValueError(f'The archived application is missing the executable {name}.')
        if run('lipo', '-archs', executable, capture=True).decode().strip() != architecture:
            raise ValueError(f'The archived executable {name} does not match {architecture}.')
    run('codesign', '--verify', '--deep', '--strict', '-R',
        f'=anchor apple generic and certificate leaf = H"{identity}"', app)
    embedded = contents / 'embedded.provisionprofile'
    if profile:
        if not embedded.is_file() or embedded.read_bytes() != profile.read_bytes():
            raise ValueError('The archived application has a different provisioning profile.')
        actual = plistlib.loads(run('codesign', '-d', '--xml', '--entitlements', '-', app, capture=True))
        if actual != entitlements:
            raise ValueError('The archived application has different signing entitlements.')
    elif embedded.exists():
        raise ValueError('The archived application has an unexpected provisioning profile.')
    if distribution:
        run('xcrun', 'stapler', 'validate', app)
        if shutil.which('syspolicy_check'):
            run('syspolicy_check', 'distribution', app)
        else:
            run('spctl', '--assess', '--type', 'execute', app)
    return info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('development', 'distribution'))
    parser.add_argument('--flutter', type=Path, required=True)
    parser.add_argument('--identity', required=True, help='Keychain signing identity fingerprint or unique full name')
    parser.add_argument('--profile', type=Path, help='Apple macOS provisioning profile for this application')
    parser.add_argument('--notary-profile', help='Existing notarytool Keychain profile name')
    parser.add_argument('--output', type=Path, required=True, help='New directory for the verified DMG and receipts')
    parser.add_argument('--pub-cache', type=Path)
    parser.add_argument('--pub-hosted-url')
    parser.add_argument('--offline', action='store_true')
    args = parser.parse_args()
    distribution = args.mode == 'distribution'
    if sys.platform != 'darwin':
        parser.error('Apple signing requires macOS with Xcode.')
    if distribution and (not args.notary_profile or not args.profile):
        parser.error('Distribution requires a Developer ID provisioning profile and --notary-profile.')
    if not distribution and args.notary_profile:
        parser.error('--notary-profile is used only for distribution.')
    import fcntl

    output = args.output.expanduser().absolute()
    profile = args.profile.expanduser().resolve(strict=True) if args.profile else None
    flutter = args.flutter.expanduser().resolve(strict=True)
    identity = signing_identity(args.identity, distribution)
    config = APP / 'macos/Runner/Configs/AppInfo.xcconfig'
    identifier = re.search(r'^PRODUCT_BUNDLE_IDENTIFIER\s*=\s*(\S+)$', config.read_text(), re.MULTILINE)[1]
    output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=output) as temporary:
        work = Path(temporary)
        signing = ['--macos-signing-identity', identity]
        entitlements = None
        if profile:
            # Embed the same input byte sequence that is used for the final archive check.
            snapshot = work / 'Ekdys.provisionprofile'
            shutil.copyfile(profile, snapshot)
            profile = snapshot
            entitlements = profile_entitlements(profile, identifier, identity, distribution)
            signing += ['--macos-provisioning-profile', profile]
        if distribution:
            signing += ['--macos-hardened-runtime']
        flutter_options = ['--flutter', flutter]
        if args.pub_cache:
            flutter_options += ['--pub-cache', args.pub_cache.expanduser().resolve()]
        if args.pub_hosted_url:
            flutter_options += ['--pub-hosted-url', args.pub_hosted_url]
        if args.offline:
            flutter_options += ['--offline']

        EVIDENCE.mkdir(parents=True, exist_ok=True)
        builder = [sys.executable, '-m', 'scripts.checks.client']
        with (EVIDENCE / 'macos-signing.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            run(*builder, 'prepare', *flutter_options, timeout=240)
            run(*builder, 'build', *flutter_options, *signing, timeout=1200)
            built = APP / 'build/macos/Build/Products/Release/Ekdys.app'
            app = work / built.name
            run('ditto', built, app)
        architecture = run('lipo', '-archs', app / 'Contents/MacOS/Ekdys', capture=True).decode().strip()
        asset_arch = {'arm64': 'arm64', 'x86_64': 'x64'}[architecture]
        name = f'Ekdys-macos-{asset_arch}' + ('' if distribution else '-development') + '.dmg'
        submission = notarize(app, work, output, args.notary_profile) if distribution else None
        archive = work / name
        build_macos_disk_image(app, archive)
        mount = work / 'mounted'
        mount.mkdir()
        run('hdiutil', 'attach', '-quiet', '-nobrowse', '-readonly', '-mountpoint', mount, archive)
        try:
            if (mount / 'Applications').readlink() != Path('/Applications'):
                raise ValueError('The disk image is missing the Applications shortcut.')
            info = verify_app(mount / 'Ekdys.app', identifier, architecture, identity, profile, entitlements, distribution)
        finally:
            run('hdiutil', 'detach', '-quiet', mount)
        digest = file_sha256(archive)
        receipt = {'archive': name, 'sha256': digest, 'bytes': archive.stat().st_size,
                   'bundle_identifier': identifier, 'version': info['CFBundleShortVersionString'],
                   'build': info['CFBundleVersion'], 'architecture': architecture, 'signing': args.mode,
                   'certificate_sha1': identity, 'embedded_provisioning_profile': profile is not None,
                   'notarization_id': submission}
        if os.environ.get('GITHUB_ACTIONS') == 'true':
            receipt.update(source_revision=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
                           flutter_revision=FLUTTER_REVISION)
        (work / 'SHA256SUMS').write_text(f'{digest}  {name}\n')
        (work / 'package.json').write_text(json.dumps(receipt, indent=2) + '\n')
        for filename in (name, 'SHA256SUMS', 'package.json'):
            (work / filename).rename(output / filename)
    print(output / name)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from None
