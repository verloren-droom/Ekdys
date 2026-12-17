"""Exercise verified plugin release archives and their publication."""
import json
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts.ekdys_tools.checksums import file_sha256
from scripts import ROOT
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir
from scripts.release import plugin_packages as release


class PluginReleaseTests(unittest.TestCase):
    def test_plugin_identifies_version_tags_only_in_its_own_namespace(self):
        tags = ['v1.0.0', 'plugin-other-v2.0.0', 'plugin-chat-v0.9.9', 'plugin-chat-v0.10.0', 'plugin-chat-v01.0.0']
        self.assertEqual(release.latest_tag('chat', tags), ((0, 10, 0), 'plugin-chat-v0.10.0'))

    def test_archive_matches_the_verified_script_and_manifest(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            project = root / 'plugins/test-project'
            source = project / 'src/client'
            source.mkdir(parents=True)
            (root / 'plugins/packages.txt').write_text('test-project/dist/client\n')
            metadata = dict(name='dev.test.example', author=dict(name='Example Team', email='team@example.org'), version='0.2.0',
                            description='Test project', repository=dict(type='git',
                                url='git+https://github.com/owner/repo.git#release=chat'))
            (project / 'package.json').write_text(json.dumps(metadata))
            (source / 'plugin.json').write_text('{"formatVersion":1,"apiVersion":1,"permissions":[]}')
            (source / 'plugin.js').write_text('globalThis.handle = () => 1;')
            subprocess.run(['node', ROOT / 'sdk/ts/dist/ekdys-plugin.mjs', 'build', '--output', 'dist'],
                           cwd=project, check=True, capture_output=True, timeout=20)
            built = project / 'dist/client'
            archive = project / 'dist/release/chat-client-v0.2.0.tar.gz'
            cli = cargo_target_dir(os.environ) / 'debug/ekdys-cli'
            report = subprocess.check_output([cli, 'inspect', '--json', '--archive', archive], timeout=20)
            archive.with_name(archive.name + '.inspect.json').write_bytes(report)
            checksums = archive.parent / 'checksums.json'
            original = checksums.read_bytes()
            with patch.object(release, 'ROOT', root):
                package, = release.prepare(root, 'owner/repo')['chat']
                self.assertEqual(package.archive, archive)
                with self.assertRaisesRegex(ValueError, 'release source'):
                    release.prepare(root, 'owner/other')
                checksums.write_text('{}')
                with self.assertRaisesRegex(ValueError, 'checksums mismatch'):
                    release.prepare(root, 'owner/repo')
                checksums.write_bytes(original)
                script = (built / 'plugin.js').read_bytes()
                (built / 'plugin.js').write_bytes(b'changed script')
                with self.assertRaisesRegex(ValueError, 'fingerprint mismatch'):
                    release.prepare(root, 'owner/repo')
                (built / 'plugin.js').write_bytes(script)
                archive.write_bytes(b'changed archive')
                with self.assertRaisesRegex(ValueError, 'fingerprint mismatch'):
                    release.prepare(root, 'owner/repo')
                metadata['description'] = 'Another project'
                (project / 'package.json').write_text(json.dumps(metadata))
                with self.assertRaisesRegex(ValueError, 'identity differs'):
                    release.prepare(root, 'owner/repo')

    def test_release_upload_checks_github_digests_before_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            archive = Path(temporary) / 'chat-client-v0.2.0.tar.gz'
            archive.write_bytes(b'archive')
            (archive.parent / 'checksums.json').write_bytes(b'{}')
            package = release.Package('client', '0.2.0', archive)
            tag = 'plugin-chat-v0.2.0'
            commit = 'b' * 40

            def reply(*args):
                if args[:2] == ('api', 'repos/owner/repo/releases/1/assets'):
                    paths = sorted(archive.parent.iterdir())
                    return json.dumps([dict(name=path.name, digest='sha256:' + file_sha256(path),
                                            size=path.stat().st_size, state='uploaded') for path in paths]).encode()
                return b''

            releases = {tag: {'draft': True, 'prerelease': False, 'id': 1, 'assets': []}}
            with patch.object(release, 'gh', side_effect=reply) as github:
                self.assertTrue(release.release_plugin('chat', [package], 'owner/repo', commit, {tag: commit}, releases))
                self.assertEqual(github.call_args.args, ('release', 'edit', tag, '--draft=false', '--latest=false'))
                result = json.loads(reply('api', 'repos/owner/repo/releases/1/assets'))
                releases[tag].update(draft=False, assets=result)
                github.reset_mock()
                self.assertTrue(release.release_plugin('chat', [package], 'owner/repo', commit, {tag: commit}, releases))
                github.assert_not_called()
