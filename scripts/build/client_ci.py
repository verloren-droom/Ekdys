#!/usr/bin/env python3
"""Build development Flutter artifacts; never publish or install a release."""
import argparse
from functools import partial
import json
import os
import platform
import plistlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

from scripts import ROOT
from scripts.checks.flutter_tests import run_flutter_tests
from scripts.ekdys_tools.client_artifacts import (
    prepare_release_bundle,
    CLIENT_CHECKS_DIRECTORY, FLUTTER_REVISION, MACOS_BUILD_INFO, PREVIEW_ASSETS, WINDOWS_BUILD_INFO, WINDOWS_TARGET,
    artifact_receipt, verify_windows_archive,
)
from scripts.ekdys_tools.client_localization import prepare_localization
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS, read_client_version, runtime_digests, write_client_metadata
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.macos_image import build_macos_disk_image
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import pinned_channel

APP = ROOT / 'apps/ekdys-client'
MACOS_FLUTTER_ARCHIVES = {
    'arm64': ('flutter_macos_arm64_3.50.1-stable.zip',
              '872883d49965e0cc1d8e477d2d87f2f45930d13f94b34889e53783586f04c715'),
    'x86_64': ('flutter_macos_3.50.1-stable.zip',
               '5c3d3bbabc8edd58eb98605047c59c31a82895cfe7d119318d0f62cdbd5d47ed'),
}


def run(command, cwd=ROOT, timeout=900):
    if os.name == 'nt':
        subprocess.run(command, cwd=cwd, check=True, timeout=timeout)
        return
    _, code, outlived = run_process_group(command, lambda child: child.wait(timeout=timeout),
                                         cwd=cwd, env=os.environ.copy())
    if code or outlived:
        raise RuntimeError(f'{Path(command[0]).name} exited with code {code}; descendants outlived owner: {outlived}')


def build_unsigned_ipa(bundle, artifact):
    """Package a device build with its executable modes and no signing material."""
    info = plistlib.loads((bundle / 'Info.plist').read_bytes())
    executable = bundle / info['CFBundleExecutable']
    if (info.get('CFBundleSupportedPlatforms') != ['iPhoneOS']
            or (info['CFBundleShortVersionString'], info['CFBundleVersion']) != read_client_version(APP)
            or executable.name != bundle.stem or executable.parent != bundle
            or not executable.is_file() or not os.access(executable, os.X_OK)):
        raise ValueError('Expected an executable iOS device build matching the client version.')
    run(['xcrun', 'lipo', executable, '-verify_arch', 'arm64'])
    run(['xcrun', 'strip', '-x', executable])
    # Flutter copies pre-signed frameworks even with --no-codesign.
    for framework in (bundle / 'Frameworks').glob('*.framework'):
        if (framework / '_CodeSignature').is_dir():
            run(['codesign', '--remove-signature', framework])
    with tempfile.TemporaryDirectory(dir=artifact.parent) as temporary:
        candidate = Path(temporary) / artifact.name
        with ZipFile(candidate, 'x', compression=ZIP_DEFLATED) as archive:
            for path in sorted(bundle.rglob('*')):
                if path.is_symlink():
                    raise ValueError('Unexpected link in the iOS device bundle.')
                if path.is_file():
                    if '_CodeSignature' in path.parts or path.name == 'embedded.mobileprovision':
                        raise ValueError('Unexpected signing material in the unsigned iOS bundle.')
                    archive.write(path, Path('Payload') / path.relative_to(bundle.parent))
        candidate.replace(artifact)


def prepare_flutter(sdk, host):
    if host == 'darwin':
        name, digest = MACOS_FLUTTER_ARCHIVES[platform.machine()]
        url = f'https://storage.googleapis.com/flutter_infra_release/releases/stable/macos/{name}'
        with tempfile.TemporaryDirectory(dir=sdk.parent) as directory:
            archive = Path(directory) / name
            print(f'Downloading pinned Flutter SDK {name}', flush=True)
            run(['curl', '--fail', '--silent', '--show-error', '--location',
                 '--proto', '=https', '--connect-timeout', '20', '--max-time', '600',
                 '--retry', '3', '--retry-max-time', '900', '--output', archive, url],
                timeout=930)
            if file_sha256(archive) != digest:
                raise RuntimeError('Flutter SDK archive SHA-256 mismatch')
            run(['ditto', '-x', '-k', archive, sdk.parent])
    else:
        run(['git', 'clone', '--filter=blob:none', '--no-checkout',
             'https://github.com/flutter/flutter.git', str(sdk)])
        run(['git', '-C', str(sdk), 'checkout', '--detach', FLUTTER_REVISION])
    actual = subprocess.check_output(['git', '-C', str(sdk), 'rev-parse', 'HEAD'], text=True).strip()
    if actual != FLUTTER_REVISION:
        raise RuntimeError('Flutter SDK identity mismatch')


def verify_linux_bundle(bundle):
    for name in ('Ekdys', *RUNTIME_PROGRAMS):
        path = bundle / name
        if not path.is_file() or not os.access(path, os.X_OK):
            raise RuntimeError(f'Linux bundle is missing the executable {name}')
    metadata = bundle / 'data/flutter_assets/assets/build-info.json'
    if json.loads(metadata.read_text())['cli']['sha256'] != runtime_digests(bundle):
        raise RuntimeError('Linux bundle CLI or worker differs from its build metadata')
    return metadata


def build_windows_installer(bundle, installer, metadata):
    compiler = os.environ.get('INNO_SETUP_COMPILER', 'ISCC.exe')
    version = json.loads(metadata.read_text())['client']['version']
    run([compiler, '/Qp', f'/DBundleDir={bundle}', f'/DProductVersion={version}',
         f'/O{installer.parent}', f'/F{installer.stem}', APP / 'windows/installer.iss'], timeout=600)
    if not installer.is_file():
        raise RuntimeError('Inno Setup did not produce the Ekdys installer')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('platform', choices=['macos', 'android', 'linux', 'windows', 'ios'])
    parser.add_argument('--ndk', type=Path)
    parser.add_argument('--android-unsigned', action='store_true', help='Prepare the unsigned release candidate for a separate signing job')
    args = parser.parse_args()
    if (args.ndk is not None) != (args.platform == 'android'):
        parser.error('--ndk is required for Android builds')
    if args.android_unsigned and args.platform != 'android':
        parser.error('--android-unsigned requires Android')
    host = {'macos': 'darwin', 'ios': 'darwin', 'android': 'linux', 'linux': 'linux', 'windows': 'win32'}
    if sys.platform != host[args.platform]:
        parser.error(f'{args.platform} requires a {host[args.platform]} runner')
    sdk = ROOT / '.cache/client-ci/flutter'
    if sdk.exists():
        raise RuntimeError('Use a fresh CI Flutter directory')
    sdk.parent.mkdir(parents=True, exist_ok=True)
    prepare_flutter(sdk, sys.platform)
    flutter = str(sdk / ('bin/flutter.bat' if args.platform == 'windows' else 'bin/flutter'))
    dart = sdk / ('bin/cache/dart-sdk/bin/dart.exe' if args.platform == 'windows' else 'bin/cache/dart-sdk/bin/dart')
    run([flutter, '--suppress-analytics', 'config', '--no-analytics'])
    targets = {'android': 'aarch64-linux-android', 'windows': WINDOWS_TARGET, 'ios': 'aarch64-apple-ios'}
    prepare_localization()
    write_client_metadata(APP, client_target=targets.get(args.platform))
    run([flutter, '--suppress-analytics', 'pub', 'get', '--enforce-lockfile'], APP)
    if args.platform != 'macos':
        analyze = [dart, '--suppress-analytics', 'analyze', '--fatal-infos']
        if sys.platform == 'linux':
            analyze = [sys.executable, Path(__file__).with_name('linux_analyzer.py'), *analyze]
        run(analyze, APP)
        run_flutter_tests(flutter, 'test/bundled_cli_process_test.dart', 'test/platform_adapters_test.dart',
                          'test/platform_boundaries_test.dart',
                          'test/server_profile_test.dart', 'test/account_channel_test.dart',
                          'test/server_network_test.dart', 'test/server_runtime_policy_test.dart',
                          'test/https_request_test.dart', 'test/device_channel_test.dart',
                          'test/release_transport_test.dart', 'test/attachment_content_test.dart',
                          'test/frames_test.dart', 'test/preview_session_test.dart',
                          'test/background_activity_test.dart', 'test/workspace_owners_test.dart',
                          'test/workspace_sync_test.dart', 'test/workspace_foreground_test.dart',
                          'test/workspace_notification_test.dart', 'test/desktop_tray_test.dart',
                          'test/plugin_preview_test.dart', 'test/plugin_progress_test.dart',
                          'test/plugin_library_test.dart',
                          'test/plugin_media_test.dart', 'test/media_surface_test.dart',
                          'test/document_review_test.dart',
                          'test/control_theme_test.dart', 'test/theme_variants_test.dart',
                          'test/selected_file_test.dart', 'test/file_export_test.dart', execute=partial(run, cwd=APP))
    if args.platform in ('linux', 'windows'):
        run_flutter_tests(flutter, '--name',
                          'a dropped attachment path|workspaces probe clipboard|returning to a recipient|'
                          'closing a workspace retires|sync settings',
                          'test/client_test.dart', execute=partial(run, cwd=APP))
    output = ROOT / ('android-candidate' if args.android_unsigned else 'client-artifact')
    output.mkdir()
    metadata = APP / 'assets/build-info.json'
    if args.platform == 'macos':
        run([sys.executable, '-m', 'scripts.build.ci_dependencies'])
        run(['npm', '--prefix', 'sdk/ts', 'run', 'build:fixtures'])
        run([sys.executable, '-m', 'scripts.checks.client', 'check', '--flutter', flutter,
             '--with-plugins'], timeout=1200)
        run([sys.executable, '-m', 'scripts.checks.client', 'build', '--flutter', flutter], timeout=1200)
        bundle = APP / 'build/macos/Build/Products/Release/Ekdys.app'
        metadata = bundle / MACOS_BUILD_INFO
        architecture = 'arm64' if platform.machine() == 'arm64' else 'x64'
        artifact = output / (PREVIEW_ASSETS['macos'] if architecture == 'arm64' else 'Ekdys-macos-x64.dmg')
        build_macos_disk_image(bundle, artifact)
        shutil.copy2(ROOT / CLIENT_CHECKS_DIRECTORY / 'package.json', output / 'package.json')
    elif args.platform == 'android':
        run([sys.executable, '-m', 'scripts.checks.client', 'android', '--flutter', flutter,
             '--ndk', str(args.ndk.resolve(strict=True)),
             *(['--android-unsigned'] if args.android_unsigned else [])], timeout=1200)
        if args.android_unsigned:
            package = json.loads((ROOT / CLIENT_CHECKS_DIRECTORY / 'android-package.json').read_text())
            artifact = output / 'unsigned.apk'
            shutil.copy2(ROOT / package['apk'], artifact)
            if artifact.stat().st_size != package['bytes'] or file_sha256(artifact) != package['sha256']:
                raise RuntimeError('Unsigned APK differs from its build receipt')
            revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
            receipt = {**package, 'artifact': artifact.name, 'source_revision': revision,
                       'flutter_revision': FLUTTER_REVISION}
            del receipt['apk']
            (output / 'candidate.json').write_text(json.dumps(receipt, indent=2) + '\n')
            return
        # AGP 9 creates unit tests only for the tested build type (debug) by
        # default. Enable the release task for this invocation and reuse the APK build.
        run(['./gradlew', ':app:testReleaseUnitTest', '-Pandroid.onlyEnableUnitTestForTheTestedBuildType=false',
             '-Ptarget-platform=android-arm64', '-Ptree-shake-icons=true'], cwd=APP / 'android')
        artifact = output / PREVIEW_ASSETS['android']
        shutil.copy2(APP / 'build/app/outputs/flutter-apk/app-release.apk', artifact)
    else:
        if args.platform == 'ios':
            channel = pinned_channel()
            run(['rustup', 'toolchain', 'install', channel, '--profile', 'minimal'])
            run(['rustup', 'target', 'add', '--toolchain', channel, targets['ios']])
        options = ['--no-codesign'] if args.platform == 'ios' else []
        run([flutter, '--suppress-analytics', 'build', args.platform, '--release', '--no-pub',
             '--tree-shake-icons', *options], APP, timeout=1200)
        bundle = APP / 'build' / {
            'linux': 'linux/x64/release/bundle',
            'windows': 'windows/x64/runner/Release',
            'ios': 'ios/iphoneos/Ekdys.app',
        }[args.platform]
        prepare_release_bundle(bundle)
        if args.platform == 'linux':
            metadata = verify_linux_bundle(bundle)
            stem = PREVIEW_ASSETS['linux'].removesuffix('.tar.gz')
            artifact = Path(shutil.make_archive(str(output / stem), 'gztar', bundle.parent, bundle.name))
        elif args.platform == 'windows':
            metadata = bundle / WINDOWS_BUILD_INFO
            signing = output / 'signing'
            signing.mkdir()
            candidate = Path(shutil.make_archive(str(signing / 'Ekdys-windows-x64-signing-input'), 'zip', bundle))
            verify_windows_archive(candidate)
            (signing / 'SHA256SUMS').write_text(f'{file_sha256(candidate)}  {candidate.name}\n')
            artifact = output / PREVIEW_ASSETS['windows']
            build_windows_installer(bundle, artifact, metadata)
        else:
            artifact = output / PREVIEW_ASSETS['ios']
            build_unsigned_ipa(bundle, artifact)
    shutil.copy2(metadata, output / 'build-info.json')
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    record = artifact_receipt(artifact, args.platform, revision)
    (output / 'artifact.json').write_text(json.dumps(record, indent=2) + '\n')
    (output / 'SHA256SUMS').write_text(record['sha256'] + '  ' + artifact.name + '\n')


if __name__ == '__main__':
    main()
