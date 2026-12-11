"""Exercise verified plugin release archives and their publication."""
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.plugin_archive import package_sha256
from scripts.release import plugin_packages as release


class PluginReleaseTests(unittest.TestCase):
    def test_plugin_identifies_version_tags_only_in_its_own_namespace(self):
        tags = ['v1.0.0', 'plugin-other-v2.0.0', 'plugin-chat-v0.9.9', 'plugin-chat-v0.10.0', 'plugin-chat-v01.0.0']
        self.assertEqual(release.latest_tag('chat', tags), ((0, 10, 0), 'plugin-chat-v0.10.0'))

    def test_archive_matches_the_verified_script_and_manifest(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            relative = Path('plugins/chat/dist/client')
            source = root / 'plugins/chat/src/client'
            built = root / 'build' / relative
            source.mkdir(parents=True)
            built.mkdir(parents=True)
            (root / 'plugins/packages.txt').write_text('chat/dist/client\n')
            raw = json.dumps(dict(id='dev.test.chat', publisher='dev.test', entry='plugin.js', version='0.2.0',
                                  target='client', repository='https://github.com/owner/repo#release=chat')).encode()
            script = b'function handle() {}'
            (source / 'plugin.json').write_bytes(raw)
            (built / 'plugin.json').write_bytes(raw)
            (built / 'plugin.js').write_bytes(script)
            (built / 'package.sha256').write_text(package_sha256(raw, script) + '\n')
            output = root / 'out'
            with patch.object(release, 'ROOT', root):
                package, = release.prepare(root / 'build', output, 'owner/repo')['chat']
                self.assertEqual(package.archive.name, 'chat-client-v0.2.0.tar.gz')
                with tarfile.open(package.archive, 'r:gz') as tar:
                    self.assertEqual(tar.extractfile('plugin.js').read(), script)
                (built / 'plugin.js').write_bytes(b'changed script')
                with self.assertRaisesRegex(ValueError, 'fingerprint mismatch'):
                    release.prepare(root / 'build', root / 'changed', 'owner/repo')

    def test_release_upload_checks_github_digests_before_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            archive = Path(temporary) / 'chat-client-v0.2.0.tar.gz'
            archive.write_bytes(b'archive')
            package = release.Package('client', '0.2.0', 'a' * 64, archive)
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
