import json
import plistlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from scripts.build import client_ci
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import (
    FLUTTER_REVISION, PREVIEW_ASSETS,
    artifact_receipt, check_host_assets, prepare_release_bundle, preview_artifact_name,
    verify_windows_archive, versioned_client_asset,
)
from scripts.ekdys_tools.client_metadata import RUNTIME_PROGRAMS, write_client_metadata
from scripts.release.stage_client_preview import stage
from scripts.release.version import product_version
from tests.support.windows_client import windows_archive


@unittest.skipUnless(sys.platform == 'linux', 'Linux child subreaper')
class AnalyzerProcessTests(unittest.TestCase):
    def test_analyzer_and_late_server_exit_status(self):
        # Exit without waiting for the server, as dart analyze can do.
        command = """
import os, sys
if os.fork():
    os._exit(int(sys.argv[1]))
os._exit(int(sys.argv[2]))
"""
        supervisor = Path(client_ci.__file__).with_name('linux_analyzer.py')
        for cli, server, expected in [(0, 0, 0), (0, 7, 7), (3, 0, 3)]:
            with self.subTest(cli=cli, server=server):
                result = subprocess.run([sys.executable, supervisor, sys.executable, '-c',
                                         command, str(cli), str(server)], timeout=5)
                self.assertEqual(result.returncode, expected)


class ClientPreviewTests(unittest.TestCase):
    revision = 'a' * 40

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.downloads = root / 'downloads'
        self.output = root / 'assets'
        self.artifacts = {}
        for platform, name in PREVIEW_ASSETS.items():
            directory = self.downloads / preview_artifact_name(platform)
            directory.mkdir(parents=True)
            artifact = directory / name
            artifact.write_bytes(platform.encode())
            receipt = artifact_receipt(artifact, platform, self.revision)
            (directory / 'artifact.json').write_text(json.dumps(receipt))
            self.artifacts[platform] = artifact

    def test_host_packages_exclude_plugin_payloads_and_stale_flutter_assets(self):
        for prefix in ('assets', 'Contents/Frameworks/App.framework/Resources', 'data'):
            check_host_assets([f'{prefix}/flutter_assets/assets/brand/logo.png'])
            with self.assertRaises(RuntimeError):
                check_host_assets([f'{prefix}/flutter_assets/assets/plugins/dev.example/logo.png'])
        for name in ('plugin.js', 'plugin.lua', 'plugin.json', 'resources-0.bin', 'resources-108.bin', 'resources.idx', 'ekdys-plugin.tar.gz'):
            with self.assertRaises(RuntimeError):
                check_host_assets([f'Resources/example/{name}'])

    def test_unsigned_ipa_has_one_device_payload_and_preserves_execute_permissions(self):
        artifact = self.artifacts['ios']
        self.assertEqual(artifact.suffix, '.ipa')
        bundle = self.output / 'Ekdys.app'
        bundle.mkdir(parents=True)
        binary = bundle / 'Ekdys'
        binary.write_bytes(b'arm64')
        binary.chmod(0o755)
        version, build = client_ci.read_client_version(client_ci.APP)
        info = dict(CFBundleExecutable='Ekdys', CFBundleSupportedPlatforms=['iPhoneOS'],
                    CFBundleShortVersionString=version, CFBundleVersion=build)
        (bundle / 'Info.plist').write_bytes(plistlib.dumps(info))
        with patch.object(client_ci, 'run'):
            client_ci.build_unsigned_ipa(bundle, artifact)
            with ZipFile(artifact) as archive:
                self.assertEqual(set(archive.namelist()),
                                 {'Payload/Ekdys.app/Ekdys', 'Payload/Ekdys.app/Info.plist'})
                self.assertTrue(archive.getinfo('Payload/Ekdys.app/Ekdys').external_attr >> 16 & 0o111)
            digest = file_sha256(artifact)
            (bundle / 'embedded.mobileprovision').touch()
            with self.assertRaisesRegex(ValueError, 'signing material'):
                client_ci.build_unsigned_ipa(bundle, artifact)
            self.assertEqual(file_sha256(artifact), digest)
            info['CFBundleSupportedPlatforms'] = ['iPhoneSimulator']
            (bundle / 'Info.plist').write_bytes(plistlib.dumps(info))
            with self.assertRaisesRegex(ValueError, 'device build'):
                client_ci.build_unsigned_ipa(bundle, artifact)

    def test_release_trims_build_outputs_and_keeps_runtime_resources(self):
        bundle = self.output
        framework = 'Frameworks/Flutter.framework'
        assets = 'data/flutter_assets'
        keep = ['Ekdys.exe', 'lib/libapp.so', 'plugin.dll', f'{framework}/PrivacyInfo.xcprivacy',
                f'{assets}/assets/brand/logo.png', f'{assets}/assets/Headers/custom.lib',
                f'{assets}/NOTICES.Z', f'{assets}/shaders/ink_sparkle.frag']
        discard = ['Ekdys.pdb', 'Ekdys.exp', 'Ekdys.lib', 'Ekdys.debug', '.DS_Store',
                   'Ekdys.dSYM/Contents/Resources/DWARF/Ekdys', f'{framework}/Headers/Flutter.h',
                   f'{framework}/Versions/A/Modules/module.modulemap']
        for name in keep + discard:
            path = bundle / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b'content')
        prepare_release_bundle(bundle)
        self.assertCountEqual([file.relative_to(bundle).as_posix()
                               for file in bundle.rglob('*') if file.is_file()], keep)
        (bundle / assets / 'kernel_blob.bin').touch()
        with self.assertRaisesRegex(RuntimeError, 'Development artifact'):
            prepare_release_bundle(bundle)

    def test_linux_bundle_verifies_both_runtime_executables_against_metadata(self):
        bundle = self.output.with_name('linux-bundle')
        metadata = bundle / 'data/flutter_assets/assets/build-info.json'
        metadata.parent.mkdir(parents=True)
        digests = {}
        for name in ('Ekdys', 'ekdys-cli', 'ekdys-worker'):
            binary = bundle / name
            binary.write_bytes(name.encode())
            binary.chmod(0o700)
            if name != 'Ekdys':
                digests[name] = file_sha256(binary)
        metadata.write_text(json.dumps({'cli': {'sha256': digests}}))
        self.assertEqual(client_ci.verify_linux_bundle(bundle), metadata)
        for name in digests:
            binary = bundle / name
            binary.write_bytes(b'different build')
            with self.assertRaisesRegex(RuntimeError, 'differs from its build metadata'):
                client_ci.verify_linux_bundle(bundle)
            binary.write_bytes(name.encode())

    def test_macos_sdk_verifies_archive_before_extraction_and_checks_revision(self):
        sdk = self.output.with_name('flutter')
        name, digest = client_ci.MACOS_FLUTTER_ARCHIVES['arm64']
        with (patch.object(client_ci.platform, 'machine', return_value='arm64'),
              patch.object(client_ci, 'run') as run,
              patch.object(client_ci, 'file_sha256', return_value='bad') as checksum,
              patch.object(client_ci.subprocess, 'check_output', return_value=FLUTTER_REVISION) as git):
            with self.assertRaisesRegex(RuntimeError, 'SHA-256 mismatch'):
                client_ci.prepare_flutter(sdk, 'darwin')
            run.assert_called_once()
            git.assert_not_called()
            checksum.return_value = digest
            run.reset_mock()
            client_ci.prepare_flutter(sdk, 'darwin')
            download, extract = [call.args[0] for call in run.call_args_list]
            self.assertEqual(download[0], 'curl')
            self.assertEqual(download[-1], 'https://storage.googleapis.com/'
                             f'flutter_infra_release/releases/stable/macos/{name}')
            self.assertEqual(extract, ['ditto', '-x', '-k', download[-2], sdk.parent])
            git.assert_called_once_with(['git', '-C', str(sdk), 'rev-parse', 'HEAD'], text=True)
            git.return_value = 'b' * 40
            with self.assertRaisesRegex(RuntimeError, 'SDK identity mismatch'):
                client_ci.prepare_flutter(sdk, 'darwin')

    def test_packaged_metadata_uses_pubspec_and_rejects_mismatched_runtime_identity(self):
        app = self.output.with_name('client')
        (app / 'assets').mkdir(parents=True)
        (app / 'pubspec.yaml').write_text('name: ekdys_client\nversion: 2.4.6+17\n')
        cli = dict(version='2.4.6', target='x86_64-pc-windows-msvc', flavor='reference')
        runtime = {name: 'b' * 64 for name in RUNTIME_PROGRAMS}
        write_client_metadata(app, cli, runtime=runtime)
        metadata = app / 'assets/build-info.json'
        valid = metadata.read_bytes()
        self.assertEqual(json.loads(valid)['client'],
                         {'version': '2.4.6', 'build': '17', 'target': cli['target'],
                          'pluginPreview': 'ekdys-preview-v2'})
        with self.assertRaisesRegex(ValueError, 'must match the client'):
            write_client_metadata(app, {**cli, 'version': '2.4.5'}, runtime=runtime)
        with self.assertRaisesRegex(ValueError, 'must match the client'):
            write_client_metadata(app, cli, client_target='x86_64-unknown-linux-gnu', runtime=runtime)
        self.assertEqual(metadata.read_bytes(), valid)
        write_client_metadata(app, {**cli, 'target': 'aarch64-linux-android'}, runtime=runtime)
        self.assertNotIn('pluginPreview', json.loads(metadata.read_bytes())['client'])

    def test_stages_one_package_per_platform(self):
        with patch('scripts.release.stage_client_preview.file_sha256', wraps=file_sha256) as digest:
            stage(self.downloads, self.output, self.revision)
        self.assertCountEqual([call.args[0] for call in digest.call_args_list],
                              [self.output / path.name for path in self.artifacts.values()])
        self.assertEqual({path.name for path in self.output.iterdir()},
                         {*PREVIEW_ASSETS.values(), 'SHA256SUMS', 'latest.json'})
        for original in self.artifacts.values():
            self.assertEqual((self.output / original.name).read_bytes(), original.read_bytes())
        with self.assertRaisesRegex(ValueError, 'already exists'):
            stage(self.downloads, self.output, self.revision)

    def test_windows_archive_requires_redistributables_and_matching_x64_runtime(self):
        windows = self.output.with_name('windows-signing-input.zip')
        windows_archive(windows)
        verify_windows_archive(windows)
        windows_archive(windows, missing={'vcruntime140_1.dll'})
        with self.assertRaisesRegex(ValueError, 'missing: vcruntime140_1.dll'):
            verify_windows_archive(windows)
        windows_archive(windows, missing={'ekdys-worker.exe'})
        with self.assertRaisesRegex(ValueError, 'missing: ekdys-worker.exe'):
            verify_windows_archive(windows)
        windows_archive(windows, replacements={'ekdys-cli.exe': b'MZ' + bytes(58) + b'\x40\x00\x00\x00PE\x00\x00\x64\x86changed'})
        with self.assertRaisesRegex(ValueError, 'differs from its build metadata'):
            verify_windows_archive(windows)
        x86_header = b'MZ' + bytes(58) + b'\x40\x00\x00\x00PE\x00\x00\x4c\x01'
        windows_archive(windows, replacements={'vcruntime140.dll': x86_header})
        with self.assertRaisesRegex(ValueError, 'non-x64 binary: vcruntime140.dll'):
            verify_windows_archive(windows)

    def test_stages_sdk_from_the_same_revision(self):
        sdk = self.output.with_name('sdk')
        sdk.mkdir()
        name = f'ekdys-plugin-sdk-{product_version()}.tgz'
        archive = sdk / name
        archive.write_bytes(b'sdk')
        receipt = dict(platform='typescript', artifact=name, source_revision='b' * 40,
                       bytes=3, sha256=file_sha256(archive))
        (sdk / 'artifact.json').write_text(json.dumps(receipt))
        with self.assertRaisesRegex(ValueError, 'receipt mismatch'):
            stage(self.downloads, self.output, self.revision, sdk=sdk)
        receipt['source_revision'] = self.revision
        (sdk / 'artifact.json').write_text(json.dumps(receipt))
        stage(self.downloads, self.output, self.revision, sdk=sdk)
        self.assertEqual((self.output / name).read_bytes(), b'sdk')

    def test_preview_attachment_names_and_checksums_use_the_selected_version(self):
        tag = f'v{product_version()}-preview.7'
        stage(self.downloads, self.output, self.revision, tag=tag)
        checksums = (self.output / 'SHA256SUMS').read_text()
        manifest = json.loads((self.output / 'latest.json').read_text())
        self.assertEqual(manifest['version'], tag[1:])
        entries = {entry['artifact']: entry for entry in manifest['assets']}
        for original in self.artifacts.values():
            name = versioned_client_asset(original.name, tag)
            self.assertEqual(file_sha256(original), file_sha256(self.output / name))
            self.assertIn(f'{file_sha256(original)}  {name}\n', checksums)
            self.assertEqual(entries[name]['sha256'], file_sha256(original))
            self.assertEqual(entries[name]['source_revision'], self.revision)

    def test_refuses_different_checkout_or_changed_bytes(self):
        with self.assertRaisesRegex(ValueError, 'receipt mismatch'):
            stage(self.downloads, self.output, 'b' * 40)
        self.assertFalse(self.output.exists())
        self.artifacts['linux'].write_bytes(b'LINUX')
        with self.assertRaisesRegex(ValueError, 'asset changed while staging'):
            stage(self.downloads, self.output, self.revision)
        self.assertFalse(self.output.exists())

    def test_receipt_rejects_duplicate_fields(self):
        receipt = self.artifacts['macos'].with_name('artifact.json')
        receipt.write_text('{"published":true,' + receipt.read_text()[1:])
        with self.assertRaisesRegex(ValueError, 'duplicate JSON field'):
            stage(self.downloads, self.output, self.revision)
        self.assertFalse(self.output.exists())

    def test_failed_copy_removes_only_the_staged_files_and_allows_retry(self):
        unrelated = self.output.with_name('keep.txt')
        unrelated.write_text('untouched')

        def copy_wrong_bytes(_source, destination):
            destination.write(b'incomplete')

        with patch('scripts.release.stage_client_preview.shutil.copyfileobj', copy_wrong_bytes):
            with self.assertRaisesRegex(ValueError, 'asset changed while staging'):
                stage(self.downloads, self.output, self.revision)
        self.assertFalse(self.output.exists())
        self.assertEqual(unrelated.read_text(), 'untouched')
        stage(self.downloads, self.output, self.revision)
        self.assertTrue((self.output / 'latest.json').is_file())
