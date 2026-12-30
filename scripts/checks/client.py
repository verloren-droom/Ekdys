#!/usr/bin/env python3
"""Check or build the Flutter client with an explicitly selected stable SDK."""
import argparse
import base64
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time

from scripts import ROOT
from scripts.checks.flutter_tests import flutter_test_command, verify_completion
from scripts.ekdys_tools.apple_account import account_probe_command
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import CLIENT_CHECKS_DIRECTORY, MACOS_BUILD_INFO, prepare_release_bundle
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir, rust_environment
from scripts.ekdys_tools.client_localization import prepare_localization
from scripts.ekdys_tools.client_metadata import runtime_digests, write_client_metadata
from scripts.ekdys_tools.android_runtime import build_runtime as build_android_runtime, verify_runtime as verify_android_runtime

APP = ROOT / 'apps/ekdys-client'
CHAT_TESTS = ROOT / 'plugins/chat-ts/test'
AGENT = ROOT / 'plugins/ai-agent'
EVIDENCE = ROOT / CLIENT_CHECKS_DIRECTORY
MACH_O_MAGICS = {b'\xca\xfe\xba\xbe', b'\xbe\xba\xfe\xca', b'\xca\xfe\xba\xbf', b'\xbf\xba\xfe\xca',
                 b'\xfe\xed\xfa\xce', b'\xce\xfa\xed\xfe', b'\xfe\xed\xfa\xcf', b'\xcf\xfa\xed\xfe'}


def gradle_download_failed(log):
    text = log.read_text(errors='replace')
    # The distribution download can redirect to Gradle's GitHub release.
    if re.search(
        r'java\.io\.IOException: Server returned HTTP response code: (?:408|429|500|502|503|504) for URL: '
        r'https://(?:downloads\.gradle\.org/distributions|github\.com/gradle/gradle-distributions/releases/download/v[^/\s]+)'
        r'/gradle-[^/\s]+-(?:bin|all)\.zip\n(?:[ \t]+at .+\n)*?[ \t]+at org\.gradle\.wrapper\.Download\.',
        text,
    ):
        return True
    return ('Received status code 429 from server' in text or re.search(
        r"could not resolve plugin artifact '(?:com\.android\.application|"
        r"org\.gradle\.kotlin\.kotlin-dsl|org\.jetbrains\.kotlin\.[a-z][a-z.-]*):",
        text,
    ) is not None)


def check_macos_clipboard(run, rust):
    # The probe supplies a private named pasteboard. Never read the user's clipboard.
    native = ROOT / 'apps/ekdys-cli/platform/macos'
    tests = ROOT / 'tests/platform/clipboard'
    swift = ['swiftc', '-parse-as-library', native / 'Clipboard.swift']
    with tempfile.TemporaryDirectory(prefix='clipboard-', dir=EVIDENCE) as directory:
        probe = Path(directory) / 'probe'
        helper = Path(directory) / 'helper'
        run('clipboard-probe', [*swift, tests / 'macos.swift', '-o', probe])
        run('clipboard-native', [probe])
        run('clipboard-helper', [*swift, native / 'ClipboardTransport.swift',
                                 tests / 'macos-worker.swift', '-o', helper])
        run('clipboard-transport', [rust['CARGO'], 'test', '--locked', '-p', 'ekdys-cli',
                                    '--lib', 'macos_native_transport', '--', '--ignored'],
            selected=dict(rust, EKDYS_TEST_CLIPBOARD_HELPER=str(helper)))


def account_signing_entitlements(profile, bundle_identifier):
    grants = profile.get("Entitlements", {})
    team = grants.get("com.apple.developer.team-identifier")
    application = grants.get("com.apple.application-identifier")
    suffix = "." + bundle_identifier
    if (not isinstance(team, str) or not re.fullmatch(r"[A-Z0-9]{10}", team)
            or team not in profile.get("TeamIdentifier", ())
            or not isinstance(application, str) or not application.endswith(suffix)
            or not re.fullmatch(r"[A-Z0-9]{10}", application[:-len(suffix)])):
        raise ValueError("The macOS provisioning profile must authorize this exact app identifier")
    with (APP / "macos/Runner/Release.entitlements").open("rb") as source:
        entitlements = plistlib.load(source)
    entitlements.update({
        "com.apple.application-identifier": application,
        "com.apple.developer.team-identifier": team,
    })
    return entitlements


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('prepare', 'check', 'ui', 'build', 'native', 'performance', 'account', 'android'))
    parser.add_argument('--flutter', type=Path, help='Flutter executable for client builds and UI checks')
    parser.add_argument('--pub-cache', type=Path)
    parser.add_argument('--pub-hosted-url', help='Explicit package registry, if the existing cache uses a mirror')
    parser.add_argument('--offline', action='store_true', help='Use only already downloaded SDK packages')
    parser.add_argument('--workspace-windows', action='store_true', help='Run the focused native multi-window journey')
    plugins = parser.add_mutually_exclusive_group()
    plugins.add_argument('--with-plugins', action='store_true', help='Build and exercise the first-party client plugins')
    plugins.add_argument('--chat-package', type=Path, help='Exercise this built chat client package in UI, native or account checks')
    parser.add_argument('--ndk', type=Path, help='Prepared Android NDK directory for Android builds')
    parser.add_argument('--android-unsigned', action='store_true', help='Build an unsigned ARM64 distribution candidate')
    parser.add_argument('--macos-signing-identity', help='Apple signing identity for the final macOS bundle')
    parser.add_argument('--macos-provisioning-profile', type=Path,
                        help='Provisioning profile for the exact macOS app identifier')
    parser.add_argument('--macos-hardened-runtime', action='store_true',
                        help='Sign the bundle and its executables with hardened runtime and a secure timestamp')
    args = parser.parse_args()
    if args.with_plugins and args.mode not in ('check', 'ui'):
        parser.error('--with-plugins requires check or ui')
    if args.workspace_windows and (args.mode != 'native' or not args.chat_package):
        parser.error('--workspace-windows requires native and --chat-package')
    signing = args.macos_signing_identity
    provisioning = args.macos_provisioning_profile
    if signing or provisioning or args.macos_hardened_runtime:
        if sys.platform != 'darwin' or args.mode != 'build' or not signing or signing == '-':
            parser.error('macOS signing options require an Apple signing identity in build mode')
    if provisioning:
        provisioning = provisioning.resolve(strict=True)
        profile = plistlib.loads(subprocess.check_output(['security', 'cms', '-D', '-i', provisioning]))
    else:
        profile = None
    if args.chat_package and args.mode not in ('check', 'ui', 'native', 'account'):
        parser.error('--chat-package requires a UI, native or account check')
    if (args.ndk is not None) != (args.mode == 'android'):
        parser.error('--ndk is required for Android builds')
    if args.android_unsigned and args.mode != 'android':
        parser.error('--android-unsigned requires android mode')
    env = os.environ.copy()
    if args.offline:
        env["CARGO_NET_OFFLINE"] = "true"
    env.update(FLUTTER_SUPPRESS_ANALYTICS='true', DART_SUPPRESS_ANALYTICS='true', CI='true')
    if args.pub_cache:
        env['PUB_CACHE'] = str(args.pub_cache.resolve())
    if args.pub_hosted_url:
        env['PUB_HOSTED_URL'] = args.pub_hosted_url
    EVIDENCE.mkdir(parents=True, exist_ok=True)
    env['XDG_CONFIG_HOME'] = str(EVIDENCE / 'flutter-config')

    def run(label, command, cwd=ROOT, timeout=300, selected=env, *, gradle_retry=None, test_report=None):
        stamp = f'{label}-{time.time_ns()}'
        log = EVIDENCE / (stamp + '.log')
        record = {'command': [str(arg) for arg in command], 'cwd': str(cwd), 'log': log.name}
        start = time.monotonic()
        try:
            with log.open('wb') as output:
                _, code, outlived = run_process_group(record['command'], lambda child: child.wait(timeout=timeout),
                    cwd=cwd, env=selected, stdout=output, stderr=subprocess.STDOUT)
            record.update(exit_code=code, descendants_outlived_owner=outlived)
            if test_report is not None and not code and not outlived:
                record['completed_tests'] = verify_completion(test_report)
        except BaseException as error:
            record['error'] = type(error).__name__
            raise
        finally:
            record['seconds'] = time.monotonic() - start
            (EVIDENCE / (stamp + '.json')).write_text(json.dumps(record, indent=2) + '\n')
        print(json.dumps(record), flush=True)
        if code and not outlived and gradle_retry is not None and gradle_download_failed(log):
            print(f'Retrying Gradle dependency resolution with repository diagnostics; see {log}', flush=True)
            time.sleep(30)
            return run(label, gradle_retry, cwd, timeout, selected)
        if code or outlived:
            raise RuntimeError(f'{label} failed; see {log}')
        return log

    if args.mode == 'account':
        if sys.platform != 'darwin':
            raise SystemExit('The native account adapter currently requires macOS')
        rust = rust_environment(env)
        cargo = rust['CARGO']
        target_root = cargo_target_dir(rust)
        with tempfile.TemporaryDirectory(prefix='account-probe-', dir=EVIDENCE) as directory:
            probe = Path(directory) / 'account-gui-probe'
            run('account-swift', account_probe_command(probe))
            run('account-cli', [cargo, 'build', '--locked', '-p', 'ekdys-cli'], selected=rust)
            selected = dict(rust, EKDYS_TEST_CLI=str(target_root/'debug/ekdys-cli'),
                            EKDYS_TEST_ACCOUNT_GUI=str(probe))
            run('account-server', [cargo, 'test', '--locked', '-p', 'ekdys-server', '--test', 'startup',
                'accounts::devices::remote::password::',
                '--', '--ignored', '--test-threads=1'], selected=selected)
            run('account-plugin-wire', [cargo, 'test', '--locked', '-p', 'ekdys-server', '--test', 'startup',
                'server_rejects_plugin_ids_from_other_packages_or_connections'], selected=selected)
            if args.chat_package:
                selected['EKDYS_TEST_CHAT_CLIENT'] = str(args.chat_package.resolve(strict=True))
                run('account-plugins', [cargo, 'test', '--locked', '-p', 'ekdys-server', '--test', 'startup',
                    'accounts::devices::remote::plugins::', '--', '--ignored'], selected=selected)
        return

    if args.flutter is None:
        parser.error('--flutter is required for client builds and UI checks')
    flutter = args.flutter.resolve(strict=True)
    flutter_command = [flutter, '--suppress-analytics']
    prepare_localization()
    write_client_metadata(APP)
    run('flutter-version', [*flutter_command, '--version', '--machine'], APP, timeout=30)
    if args.mode == 'prepare':
        run('pub', [*flutter_command, 'pub', 'get', '--enforce-lockfile', *(['--offline'] if args.offline else [])], APP, timeout=180)
        return
    rust = rust_environment(env)
    if args.mode == 'android':
        runtime = build_android_runtime(ROOT, APP, args.ndk, rust, run, offline=args.offline)
        android_env = {**env, 'ORG_GRADLE_PROJECT_ekdysUnsignedRelease': str(args.android_unsigned).lower()}
        apk = APP/'build/app/outputs/flutter-apk/app-release.apk'
        if args.android_unsigned:
            # Flutter otherwise replaces the Gradle ABI selection with its full supported list.
            android_env['ORG_GRADLE_PROJECT_disable-abi-filtering'] = 'true'
            apk = APP/'build/app/outputs/apk/release/app-release-unsigned.apk'
            apk.unlink(missing_ok=True)
        command = ['build', 'apk', '--release', '--no-pub',
                   '--target-platform', 'android-arm64', '--tree-shake-icons']
        run('android-release', [*flutter_command, *command], APP, timeout=1200, selected=android_env,
            gradle_retry=[*flutter_command, '--verbose', *command]
            if os.environ.get('GITHUB_ACTIONS') == 'true' else None)
        verify_android_runtime(apk, runtime)
        record = {'apk': str(apk.relative_to(ROOT)), 'bytes': apk.stat().st_size,
                  'sha256': file_sha256(apk), 'runtime': runtime}
        (EVIDENCE/'android-package.json').write_text(json.dumps(record, indent=2)+'\n')
        print(json.dumps(record), flush=True)
        return
    cargo = rust['CARGO']
    target_root = cargo_target_dir(rust)
    if args.mode in ('check', 'ui'):
        if args.mode == 'check':
            run('rust-format', [cargo, 'fmt', '-p', 'ekdys-cli', '--', '--check'], selected=rust)
            run('rust-clippy', [cargo, 'clippy', '--locked', '-p', 'ekdys-cli', '--all-targets', '--', '-D', 'warnings'], selected=rust)
            run('rust-gui', [cargo, 'test', '--locked', '-p', 'ekdys-cli', '--lib', 'gui'], selected=rust)
            run('rust-servers', [cargo, 'test', '--locked', '-p', 'ekdys-cli', '--test', 'servers'], selected=rust)
            run('rust-build', [cargo, 'build', '--locked', '-p', 'ekdys-cli', '-p', 'ekdys-worker'], selected=rust)
            if sys.platform == 'darwin':
                check_macos_clipboard(run, rust)
        run('dart-format', [flutter.with_name('dart'), 'format', '--output=none', '--set-exit-if-changed',
            'lib', 'test', CHAT_TESTS/'native_journey.dart', CHAT_TESTS/'installed_client_test.dart',
            AGENT/'test/desktop_journey_test.dart'], APP)
        run('flutter-analyze', [flutter.parent / 'cache/dart-sdk/bin/dart', '--suppress-analytics',
                               'analyze', '--fatal-infos'], APP)
        packages = {}
        if args.with_plugins:
            run('client-plugins', ['node', 'plugins/build.mjs', 'chat-ts', 'ai-agent'])
            packages = {'CHAT': CHAT_TESTS.parent/'dist/client', 'AGENT': AGENT/'dist/client'}
        elif args.chat_package:
            packages['CHAT'] = args.chat_package
        with tempfile.TemporaryDirectory(prefix='flutter-', dir=EVIDENCE) as directory:
            report = Path(directory) / 'events.jsonl'
            tests = flutter_test_command(
                flutter,
                '--dart-define=EKDYS_TEST_CLI=' + str(target_root/'debug/ekdys-cli'),
                '--dart-define=EKDYS_TEST_PACKAGE=' + str(ROOT/'tests/fixtures/plugins/widget-js'),
                *(f'--dart-define=EKDYS_TEST_{name}_PACKAGE={path.resolve(strict=True)}'
                  for name, path in packages.items()),
                report=report,
            )
            run('flutter-tests', tests, APP, test_report=report)
        run('docs', [sys.executable, '-m', 'scripts.checks.docs'])
        return
    if sys.platform != 'darwin':
        raise SystemExit('This packaging step currently qualifies macOS only; other platform runners are shared-source targets.')
    if shutil.disk_usage(APP).free < 2 * 1024**3:
        raise SystemExit('Need at least 2 GiB free for a client build')
    run('rust-release', [cargo, 'build', '--locked', '--release', '-p', 'ekdys-cli', '-p', 'ekdys-worker',
        *(['--offline'] if args.offline else [])], selected=rust)
    info = run('cli-build-info', [target_root/'release/ekdys-cli', 'update', 'build-info'], timeout=30)
    runtime = runtime_digests(target_root/'release')
    cli_info = json.loads(info.read_text())
    write_client_metadata(APP, cli_info, runtime=runtime)
    native = args.mode == 'native'
    probe = args.mode in ('native', 'performance')
    target = ['--target', f'test/journeys/{args.mode}_journey.dart'] if probe else []
    # The final signing step runs after thinning the binary and adding the worker.
    # The Xcode project may select a developer identity absent from a release signer.
    compile_env = {**env, 'FLUTTER_XCODE_CODE_SIGNING_ALLOWED': 'NO'}
    run('flutter-release', [*flutter_command, 'build', 'macos', '--release', '--no-pub', '--tree-shake-icons', *target],
        APP, timeout=600, selected=compile_env)
    bundle = APP/'build/macos/Build/Products/Release/Ekdys.app'
    if probe:
        # The probe and its admitted synthetic package never enter the product.
        destination = EVIDENCE / f'{args.mode}-{time.time_ns()}' / bundle.name
        shutil.copytree(bundle, destination, symlinks=True)
        bundle = destination
        if native:
            # Give the GUI journey its own macOS container and desktop session lock.
            info_path = bundle/'Contents/Info.plist'
            info = plistlib.loads(info_path.read_bytes())
            info['CFBundleIdentifier'] += '.journey'
            info_path.write_bytes(plistlib.dumps(info))
            shutil.copytree(ROOT/'tests/fixtures/plugins/widget-js', bundle/'Contents/Resources/synthetic-plugin')
            if args.chat_package:
                chat = bundle/'Contents/Resources/chat-journey-package'
                chat.mkdir()
                names = ['plugin.json', 'plugin.js']
                from scripts.ekdys_tools.plugin_archive import resource_packs
                names.extend(resource_packs(json.loads((args.chat_package / 'plugin.json').read_bytes())))
                for name in names:
                    shutil.copy2(args.chat_package / name, chat / name)
    arch = subprocess.check_output(['uname', '-m'], text=True).strip()
    for name in runtime:
        destination = bundle/'Contents/MacOS'/name
        # Replace the signed vnode so macOS does not reuse its old code signature.
        with tempfile.TemporaryDirectory(dir=destination.parent) as temporary:
            candidate = Path(temporary) / name
            shutil.copy(target_root/'release'/name, candidate)
            candidate.replace(destination)
    if runtime_digests(bundle/'Contents/MacOS') != runtime:
        raise RuntimeError('Bundled CLI runtime changed before signing')
    # Release deployment has one architecture. Preserve required engine/runtime
    # and notices; remove only slices that cannot execute on this target.
    for path in sorted(bundle.rglob('*')):
        if not path.is_file() or path.is_symlink():
            continue
        with path.open('rb') as source:
            magic = source.read(4)
        if magic not in MACH_O_MAGICS:
            continue
        architectures = subprocess.check_output(['lipo', '-archs', path], text=True).split()
        if arch not in architectures:
            raise RuntimeError(f'Mach-O file has no {arch} slice: {path.relative_to(bundle)}')
        if len(architectures) > 1:
            output = path.with_name(path.name + '.single-arch')
            run('thin', ['lipo', path, '-thin', arch, '-output', output])
            output.replace(path)
    # Rust and the packaged frameworks are already stripped. Keep the Swift runner's external symbols.
    run('strip-runner', ['xcrun', 'strip', '-x', bundle/'Contents/MacOS/Ekdys'])
    if not probe:
        prepare_release_bundle(bundle)
        aot = (bundle/'Contents/Frameworks/App.framework/Versions/A/App').read_bytes()
        if any(marker in aot for marker in (b'EKDYS_NATIVE_RESULT', b'EKDYS_UI_IMAGE', b'EKDYS_CHAT_IMAGE', b'EKDYS_PERF_RESULT', b'EKDYS_PERF_READY')):
            raise RuntimeError('Test entrypoint in product package')
    sign = ['codesign', '--force', '--sign', signing or '-']
    if args.macos_hardened_runtime:
        sign += ['--options', 'runtime', '--timestamp']
    for name in ('ekdys-cli', 'ekdys-worker'):
        run('sign-child', [*sign, '--entitlements', APP/'macos/Child.entitlements', bundle/'Contents/MacOS'/name])
    # Signing changes the child bytes. Seal their final digests inside the
    # App framework before signing that framework and the enclosing bundle.
    signed_runtime = runtime_digests(bundle/'Contents/MacOS')
    metadata = bundle / MACOS_BUILD_INFO
    if not metadata.is_file():
        raise RuntimeError('Missing macOS Flutter build information')
    write_client_metadata(APP, cli_info, runtime=signed_runtime, destination=metadata)
    for framework in sorted((bundle/'Contents/Frameworks').glob('*.framework')):
        run('sign-framework', [*sign, framework])
    embedded_profile = bundle / 'Contents/embedded.provisionprofile'
    with tempfile.TemporaryDirectory(dir=EVIDENCE) as temporary:
        entitlements = APP / 'macos/Runner/Release.entitlements'
        if profile is not None:
            with (bundle / 'Contents/Info.plist').open('rb') as info:
                identifier = plistlib.load(info)['CFBundleIdentifier']
            entitlements = Path(temporary) / 'Runner.entitlements'
            entitlements.write_bytes(plistlib.dumps(account_signing_entitlements(profile, identifier)))
            shutil.copyfile(provisioning, embedded_profile)
        else:
            embedded_profile.unlink(missing_ok=True)
        run('sign-app', [*sign, '--entitlements', entitlements, bundle])
    run('verify', ['codesign', '--verify', '--deep', '--strict', bundle])
    if json.loads(metadata.read_bytes())['cli']['sha256'] != runtime_digests(bundle/'Contents/MacOS'):
        raise RuntimeError('Signed macOS CLI or worker differs from its build metadata')
    entries = sorted(bundle.rglob('*'))
    files = [path for path in entries if path.is_file() and not path.is_symlink()]
    hashes = {str(path.relative_to(bundle)): file_sha256(path) for path in files}
    report = {'bundle':str(bundle.relative_to(ROOT)), 'architecture':arch, 'mode':'Release',
        'includes_cli_and_worker':True, 'logical_file_bytes':sum(path.stat().st_size for path in files),
        'local_ad_hoc_only': signing is None, 'sha256':hashes}
    (EVIDENCE/(args.mode + '-package.json' if probe else 'package.json')).write_text(json.dumps(report, indent=2)+'\n')
    print(json.dumps({k:v for k,v in report.items() if k!='sha256'}))
    if args.mode == 'performance':
        from scripts.ekdys_tools.client_performance import measure
        measure(bundle, EVIDENCE)
    if native:
        selected = {**env, 'EKDYS_TEST_WORKSPACE_WINDOWS': '1' if args.workspace_windows else '0'}
        log = run('native-journey', [bundle/'Contents/MacOS/Ekdys'],
                  timeout=60 if args.workspace_windows else 120, selected=selected)
        lines = log.read_text().splitlines()
        results = [json.loads(line.split('EKDYS_NATIVE_RESULT ', 1)[1]) for line in lines if line.startswith('EKDYS_NATIVE_RESULT ')]
        if len(results) != 1:
            raise RuntimeError(f'Native journey requires one completion result, got {len(results)}; see {log}')
        result = results[0]
        if not result.get('passed'):
            raise RuntimeError('Native journey did not pass')
        if args.workspace_windows:
            if not result.get('workspace_windows'):
                raise RuntimeError('Native window journey did not complete')
            (EVIDENCE/'workspace-windows-result.json').write_text(json.dumps(result, indent=2)+'\n')
            return
        if args.chat_package and not result.get('chat_navigation_and_cleanup'):
            raise RuntimeError('Native chat journey did not pass')
        if result.get('chat_navigation_and_cleanup'):
            markers = json.loads((CHAT_TESTS / 'native_screenshots.json').read_text())
            for marker, name in markers.items():
                marker += ' '
                data = next(line.split(marker, 1)[1] for line in lines if marker in line)
                (EVIDENCE/name).write_bytes(base64.b64decode(data, validate=True))
        pixels = next(line.split('EKDYS_UI_IMAGE ', 1)[1] for line in lines if 'EKDYS_UI_IMAGE ' in line)
        (EVIDENCE/'native-workspace.png').write_bytes(base64.b64decode(pixels, validate=True))
        for marker, name in [('EKDYS_RESOURCE_IMAGE ', 'native-resource.png'), ('EKDYS_EMPTY_IMAGE ', 'native-empty.png'), ('EKDYS_LIGHT_IMAGE ', 'native-light.png'), ('EKDYS_SETTINGS_IMAGE ', 'native-settings.png'), ('EKDYS_LANGUAGE_MENU_IMAGE ', 'native-language-menu.png'), ('EKDYS_KEYBOARD_IMAGE ', 'native-keyboard.png'), ('EKDYS_VERSIONS_IMAGE ', 'native-versions.png'), ('EKDYS_THEME_IMAGE ', 'native-theme.png'), ('EKDYS_THEME_SELECTED_IMAGE ', 'native-theme-selected.png'), ('EKDYS_THEME_OPTIONS_IMAGE ', 'native-theme-options.png'), ('EKDYS_COMPACT_IMAGE ', 'native-compact.png'), ('EKDYS_PHONE_IMAGE ', 'native-phone.png'), ('EKDYS_ACCOUNT_MENU_IMAGE ', 'native-account-menu.png'), ('EKDYS_LANDSCAPE_BOTTOM_IMAGE ', 'native-landscape-bottom.png'), ('EKDYS_LANDSCAPE_SIDEBAR_IMAGE ', 'native-landscape-sidebar.png'), ('EKDYS_SHORTCUTS_IMAGE ', 'native-shortcuts.png'), ('EKDYS_SHORTCUTS_END_IMAGE ', 'native-shortcuts-end.png'), ('EKDYS_SHORTCUTS_MENU_IMAGE ', 'native-shortcuts-menu.png'), ('EKDYS_NAVIGATION_FOLDER_IMAGE ', 'native-navigation-folder.png')]:
            data = next(line.split(marker, 1)[1] for line in lines if marker in line)
            (EVIDENCE/name).write_bytes(base64.b64decode(data, validate=True))
        (EVIDENCE/'native-result.json').write_text(json.dumps(result, indent=2)+'\n')


if __name__ == '__main__':
    main()
