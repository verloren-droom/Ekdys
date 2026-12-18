"""Exercise version selection and draft publication without contacting GitHub."""
import json
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from scripts.build import server_setup
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import PREVIEW_ASSETS, artifact_receipt, versioned_client_asset
from scripts.release import android, auto_version, client_archives, client_manifest, native_archives, notes, publish_native, server, stable, version


class StableReleaseTests(unittest.TestCase):
    def test_release_notes_use_only_the_exact_tag_section(self):
        with tempfile.TemporaryDirectory() as temporary:
            changelog = Path(temporary) / 'CHANGELOG.md'
            changelog.write_text('# Changes\n\n## v0.2.0\n\n- Stable\n\n## v0.2.0-preview.1\n\n- Preview\n')
            self.assertEqual(notes.release_notes('v0.2.0', changelog), '- Stable\n')
            self.assertEqual(notes.release_notes('v0.2.0-preview.1', changelog), '- Preview\n')
            for tag in ('v0.2.1', 'v0.2.0-preview.2', '../v0.2.0'):
                with self.assertRaises(ValueError):
                    notes.release_notes(tag, changelog)

    def test_native_archives_preserve_verified_programs_and_refuse_changed_bytes(self):
        commit, tag = 'a' * 40, 'v0.2.0'
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'native-builds'
            destination = root / 'archives'
            destination.mkdir()
            targets = json.loads(Path(native_archives.__file__).with_name('native_targets.json').read_text())
            for entry in targets['include']:
                candidate = source / f"native-candidate-{entry['target']}-{entry['flavor']}"
                candidate.mkdir(parents=True)
                files = []
                for name in native_archives.NAMES:
                    binary = candidate / name
                    binary.write_text(name)
                    files.append(dict(name=name, bytes=binary.stat().st_size, sha256=file_sha256(binary)))
                record = dict(format=1, version=tag[1:], sourceRevision=commit, files=files,
                              target=entry['target'], flavor=entry['flavor'])
                (candidate / 'release.json').write_text(json.dumps(record))
                if 'Server' in entry.get('archives', []):
                    server_setup.build(candidate / server_setup.NAME)
            paths = {}
            for application in native_archives.PROGRAMS:
                packaged = native_archives.pack(source, destination, tag, commit, application)
                self.assertEqual({key[0] for key in packaged}, {application})
                paths.update(packaged)
            self.assertEqual({path.name for path in paths.values()}, {
                f"ekdys-{application.lower()}-{tag[1:]}-{entry['platform']}.tar.gz"
                for entry in targets['include'] for application in entry.get('archives', [])
            })
            for (application, _, _), path in paths.items():
                with tarfile.open(path, 'r:gz') as archive:
                    programs = native_archives.PROGRAMS[application]
                    expected = [name for name in native_archives.NAMES if name in programs]
                    if application == 'Server':
                        expected.extend(('release.json', server_setup.NAME))
                    self.assertEqual(archive.getnames(), expected)
                    for name in programs:
                        self.assertEqual(archive.getmember(name).mode, 0o755)
                        self.assertEqual(archive.extractfile(name).read(), name.encode())
                    if application == 'Server':
                        member = archive.getmember(server_setup.NAME)
                        self.assertEqual(member.mode, 0o755)
                        if os.name == 'posix':
                            with tempfile.TemporaryDirectory(dir=root) as isolated:
                                directory = Path(isolated)
                                command = directory / member.name
                                command.write_bytes(archive.extractfile(member).read())
                                command.chmod(member.mode)
                                for name in ('ekdys-server', 'ekdys-cli'):
                                    program = directory / name
                                    program.write_text('#!/bin/sh\nexit 0\n')
                                    program.chmod(0o700)
                                result = subprocess.run([command, '--help'], cwd=root, check=True,
                                                        capture_output=True, timeout=10)
                                self.assertIn(b'{inputs,mail,users,client}', result.stdout)
                                result = subprocess.run([command, 'mail', 'setup', 'unused', 'unused'], cwd=root,
                                                        capture_output=True, text=True, encoding='utf-8', timeout=10)
                                self.assertEqual(result.returncode, 0, result.stderr)
                                logs = [line.removeprefix('结果日志：') for line in result.stderr.splitlines()
                                        if line.startswith('结果日志：')]
                                self.assertEqual(len(logs), 1, result.stderr)
                                log = Path(logs[0])
                                try:
                                    self.assertEqual(log.stat().st_mode & 0o777, 0o600)
                                    self.assertEqual(json.loads(log.read_text())['status'], 'succeeded')
                                finally:
                                    if log.name.startswith('ekdys-setup-'):
                                        log.unlink()
            with (patch.dict('os.environ', {'GITHUB_ACTIONS': 'true', 'NATIVE_RUN': '1'}),
                  patch('sys.argv', ['native_archives', 'Server', str(source)]),
                  patch.object(native_archives, 'select_run', return_value=(tag, commit)),
                  patch.object(native_archives, 'publish_archives') as publish):
                native_archives.main()
                publish.assert_called_once()
                published_tag, revision, files = publish.call_args.args
                self.assertEqual((published_tag, revision), (tag, commit))
                self.assertCountEqual([path.name for path in files], [
                    'ekdys-server-0.2.0-linux-x64.tar.gz',
                    'ekdys-server-0.2.0-macos-arm64.tar.gz',
                    'server.json',
                ])
            publisher = next(entry for entry in targets['include'] if 'Server' in entry.get('archives', []))
            package = source / f"native-candidate-{publisher['target']}-{publisher['flavor']}"
            (package / 'ekdys-server').write_bytes(b'x' * len('ekdys-server'))
            rejected = root / 'rejected'
            rejected.mkdir()
            with self.assertRaisesRegex(ValueError, 'differs from its receipt'):
                native_archives.pack(source, rejected, tag, commit, 'Server')

    def test_server_publishes_separately_and_checks_tag_revision(self):
        repository, product_tag, commit = 'owner/repo', 'v0.2.0', 'a' * 40
        server_tag = 'server-v0.2.0'
        reference = f'refs/tags/{server_tag}'
        paths = [Path('ekdys-server-0.2.0-linux-x64.tar.gz'), Path('server.json')]
        responses = [b'[]', b'{}', b'']
        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': repository}),
              patch.object(server, 'tagged_commit', side_effect=[commit, commit]) as lookup,
              patch.object(server, 'gh', side_effect=responses) as gh,
              patch.object(server, 'draft', return_value={'draft': True}),
              patch.object(server, 'upload_assets') as upload):
            server.publish_archives(product_tag, commit, paths)
            self.assertEqual([call.args for call in lookup.call_args_list], [(product_tag,), (server_tag,)])
            self.assertEqual(gh.call_args_list[1].args,
                             ('api', '--method', 'POST', 'repos/owner/repo/git/refs',
                              '-f', f'ref={reference}', '-f', f'sha={commit}'))
            upload.assert_called_once_with(server_tag, paths, allow_published=True)
            self.assertEqual(gh.call_args.args,
                             ('release', 'edit', server_tag, '--draft=false', '--prerelease=false', '--latest=false'))
        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': repository}),
              patch.object(server, 'tagged_commit', side_effect=[commit, 'b' * 40]),
              patch.object(server, 'gh', return_value=json.dumps([{'ref': reference}]).encode()),
              patch.object(server, 'upload_assets') as upload):
            with self.assertRaisesRegex(ValueError, 'server tag does not select'):
                server.publish_archives(product_tag, commit, paths)
            upload.assert_not_called()

    def test_signed_native_assets_only_stage_in_the_server_release(self):
        commit, tag = 'a' * 40, 'v0.2.0'
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary)
            (source / 'release.json').write_text(json.dumps({
                'version': tag[1:], 'sourceRevision': commit, 'sequence': 1,
                'target': 'aarch64-apple-darwin', 'flavor': 'reference',
            }))

            def export(selected, output):
                self.assertEqual(selected, source)
                output.mkdir()
                (output / 'release-aarch64-apple-darwin-reference.sig').write_text('public signature')

            with (patch.dict('os.environ', {'GITHUB_ACTIONS': 'true', 'PUBLISH_RELEASE': 'true'}),
                  patch('sys.argv', ['publish_native', '--source', str(source), '--tag', tag]),
                  patch.object(publish_native, 'context', return_value=(tag, commit)),
                  patch.object(publish_native, 'assets', side_effect=export),
                  patch.object(publish_native, 'release_tag', return_value='server-' + tag) as select,
                  patch.object(publish_native, 'upload_assets') as upload):
                publish_native.main()
                select.assert_called_once_with(tag, commit)
                release_tag, paths = upload.call_args.args
                self.assertEqual(release_tag, 'server-' + tag)
                self.assertEqual([path.name for path in paths], ['release-aarch64-apple-darwin-reference.sig'])
                self.assertEqual(upload.call_args.kwargs, {'allow_published': True})

    def test_android_candidate_selection_recovers_successful_build_after_signing_failure(self):
        repository, tag, commit = 'owner/repo', 'v0.1.1', 'a' * 40
        run = dict(path='.github/workflows/client-android-release.yml', head_branch=tag,
                   head_sha=commit, status='completed', conclusion='failure', event='push',
                   head_repository={'full_name': repository})
        jobs = [dict(name='signed-android / candidate', conclusion='success'),
                dict(name='signed-android / signing', conclusion='failure')]

        def result(*args):
            return json.dumps({'jobs': jobs} if '/jobs?' in args[-1] else run).encode()

        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': repository}),
              patch.object(android, 'gh', side_effect=result), patch.object(android, 'tagged_commit', return_value=commit)):
            self.assertEqual(android.select('123'), (tag, commit))
            jobs[0]['conclusion'] = 'failure'
            with self.assertRaisesRegex(ValueError, 'candidate job did not succeed'):
                android.select('123')

    def test_android_rebuild_requires_manual_same_default_branch_revision_and_published_release(self):
        repository, tag, commit = 'owner/repo', f'v{version.product_version()}', 'a' * 40
        branch = 'release/default'
        event_directory = tempfile.TemporaryDirectory()
        self.addCleanup(event_directory.cleanup)
        event = Path(event_directory.name) / 'event.json'
        event.write_text(json.dumps({'repository': {'default_branch': branch}}))
        run = dict(path='.github/workflows/client-android-release.yml', head_branch=branch,
                   head_sha=commit, status='completed', conclusion='success', event='workflow_dispatch',
                   head_repository={'full_name': repository})
        env = dict(GITHUB_REPOSITORY=repository, GITHUB_REF=f'refs/heads/{branch}', GITHUB_EVENT_PATH=str(event),
                   GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_SHA=commit)
        with (patch.dict('os.environ', env), patch.object(android, 'gh', side_effect=lambda *args: json.dumps(
                {'jobs': [dict(name='candidate', conclusion='success')]} if '/jobs?' in args[-1] else run).encode()),
              patch.object(android, 'draft', return_value={'draft': False}) as release):
            self.assertEqual(android.select('123', tag), (tag, commit))
            with self.assertRaisesRegex(ValueError, 'current stable tag revision'):
                android.select('123')
            release.return_value = {'draft': True}
            with self.assertRaisesRegex(ValueError, 'published stable version'):
                android.select('123', tag)
            release.return_value = {'draft': False}
            run['head_sha'] = 'b' * 40
            with self.assertRaisesRegex(ValueError, 'same default-branch revision'):
                android.select('123', tag)

    def test_apple_release_stages_a_disk_image_and_ios_archive_from_the_same_run(self):
        commit, tag, run = 'a' * 40, 'v' + version.product_version(), '123'
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for platform in ('macos', 'ios'):
                directory = root / platform
                directory.mkdir()
                asset = directory / PREVIEW_ASSETS[platform]
                asset.write_bytes(platform.encode())
                (directory / 'artifact.json').write_text(json.dumps(artifact_receipt(asset, platform, commit)))
            def verify(selected, paths, *, schedule):
                self.assertEqual(selected, tag)
                self.assertTrue(schedule)
                self.assertEqual(len(paths), 4)
                files = {path.name: path for path in paths}
                for platform, signing in (('macos', 'ad-hoc'), ('ios', 'unsigned')):
                    name, receipt_name = stable.client_assets(platform, tag)
                    receipt = json.loads(files[receipt_name].read_text())
                    self.assertEqual((receipt['code_signing'], receipt['build_run']), (signing, int(run)))
                    self.assertEqual(receipt['artifact'], name)
                    self.assertEqual(receipt['sha256'], file_sha256(files[name]))
                self.assertIn(f'ekdys-{tag[1:]}-macos-arm64.dmg', files)
                self.assertIn(f'ekdys-{tag[1:]}-ios-arm64-unsigned.ipa', files)

            with (patch.object(client_archives, 'source_run', return_value=(tag, commit)),
                  patch.object(client_archives, 'draft', return_value={'draft': True}),
                  patch.object(client_archives, 'upload_assets', side_effect=verify) as upload):
                client_archives.stage(run, version.ROOT, root)
                upload.assert_called_once()
                (root / 'ios' / PREVIEW_ASSETS['ios']).write_bytes(b'IOS')
                upload.reset_mock()
                with self.assertRaisesRegex(ValueError, 'digest mismatch'):
                    client_archives.stage(run, version.ROOT, root)
                upload.assert_not_called()

    def test_apple_run_must_match_the_stable_tag_commit(self):
        repository, tag, commit = 'owner/repo', 'v0.1.1', 'a' * 40
        run = dict(path='.github/workflows/client.yml', head_branch=tag, head_sha=commit, event='workflow_dispatch',
                   status='completed', conclusion='success', head_repository={'full_name': repository})
        jobs = [{'name': name, 'conclusion': 'success'} for name in client_archives.APPLE_BUILD_JOBS]
        replies = [json.dumps(run), json.dumps({'jobs': jobs}), json.dumps(run)]
        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': repository}),
              patch.object(client_archives, 'gh', side_effect=replies),
              patch.object(client_archives, 'tagged_commit', return_value=commit) as selected):
            self.assertEqual(client_archives.source_run('123'), (tag, commit))
            selected.return_value = 'b' * 40
            with self.assertRaisesRegex(ValueError, 'unchanged stable tag'):
                client_archives.source_run('123')

    def test_desktop_archives_are_verified_before_publishing_as_previews(self):
        commit, tag, run = 'a' * 40, 'v0.2.0', '123'
        for platform, names in (
            ('windows', ('ekdys-0.2.0-windows-x64-preview-setup.exe',
                         'staged-ekdys-0.2.0-windows-x64-preview-setup.exe.json')),
            ('linux', ('ekdys-0.2.0-linux-x64-preview.tar.gz',
                       'staged-ekdys-0.2.0-linux-x64-preview.tar.gz.json')),
        ):
            with self.subTest(platform=platform), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                candidate = directory / PREVIEW_ASSETS[platform]
                candidate.write_bytes(b'preview')
                (directory / 'artifact.json').write_text(json.dumps(artifact_receipt(candidate, platform, commit)))

                def verify(selected, paths, *, schedule, allow_published):
                    self.assertEqual(selected, tag)
                    self.assertTrue(schedule and allow_published)
                    archive, receipt = paths
                    self.assertEqual((archive.name, receipt.name), names)
                    self.assertEqual(archive.read_bytes(), candidate.read_bytes())
                    record = json.loads(receipt.read_text())
                    self.assertEqual((record['artifact'], record['sha256']), (archive.name, file_sha256(archive)))
                    self.assertEqual((record['source_revision'], record['code_signing']), (commit, 'unsigned'))

                with (patch.object(client_archives, 'source_run', return_value=(tag, commit)) as selected,
                      patch.object(client_archives, 'upload_assets', side_effect=verify) as upload):
                    client_archives.stage_preview(run, directory, platform)
                    selected.assert_called_once_with(run, {f'{platform} client'})
                    upload.assert_called_once()
                    candidate.write_bytes(b'X' * candidate.stat().st_size)
                    upload.reset_mock()
                    with self.assertRaisesRegex(ValueError, 'digest mismatch'):
                        client_archives.stage_preview(run, directory, platform)
                    upload.assert_not_called()

    def test_windows_signing_selects_only_the_requested_stable_tag_and_commit(self):
        repository, tag, commit = 'owner/repo', f'v{version.product_version()}', 'a' * 40
        run = dict(path='.github/workflows/client.yml', head_branch=tag, head_sha=commit,
                   event='workflow_dispatch', status='completed', conclusion='failure',
                   head_repository={'full_name': repository})
        jobs = [dict(name='windows client', conclusion='success'),
                dict(name='android', conclusion='failure')]

        def result(*args):
            return json.dumps({'jobs': jobs} if '/jobs?' in args[-1] else run).encode()

        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'outputs'
            env = dict(GITHUB_ACTIONS='true', GITHUB_REPOSITORY=repository, GITHUB_REF_TYPE='tag',
                       GITHUB_REF_NAME=tag, GITHUB_SHA=commit, CLIENT_RUN='123', GITHUB_OUTPUT=str(output))
            with (patch.dict('os.environ', env), patch.object(client_archives, 'gh', side_effect=result),
                  patch.object(client_archives, 'tagged_commit', return_value=commit),
                  patch('sys.argv', ['client_archives', 'select-windows-signing'])):
                client_archives.main()
                self.assertEqual(output.read_text().splitlines(),
                                 [f'commit={commit}', 'artifact=Ekdys-windows-x64-preview-setup'])
                with patch.dict('os.environ', {'GITHUB_SHA': 'b' * 40}):
                    with self.assertRaisesRegex(ValueError, 'selected stable tag and commit'):
                        client_archives.main()
                run['head_branch'] = 'v9.8.7'
                with self.assertRaisesRegex(ValueError, 'selected stable tag and commit'):
                    client_archives.main()
                run['head_branch'] = tag
                for overall, windows in [('failure', 'failure'), ('success', 'skipped')]:
                    run['conclusion'] = overall
                    jobs[0]['conclusion'] = windows
                    with self.subTest(overall=overall, windows=windows), self.assertRaisesRegex(
                            ValueError, 'requested client archives'):
                        client_archives.main()

    def test_completed_apple_builds_can_stage_when_another_platform_failed(self):
        repository, tag, commit = 'owner/repo', 'v0.1.1', 'a' * 40
        run = dict(path='.github/workflows/client.yml', head_branch=tag, head_sha=commit, event='push',
                   status='completed', conclusion='failure', head_repository={'full_name': repository})
        jobs = [dict(name='macos', conclusion='success'), dict(name='ios client', conclusion='success'),
                dict(name='android', conclusion='failure')]

        def result(*args):
            return json.dumps({'jobs': jobs} if '/jobs?' in args[-1] else run).encode()

        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': repository}),
              patch.object(client_archives, 'gh', side_effect=result), patch.object(client_archives, 'tagged_commit', return_value=commit)):
            self.assertEqual(client_archives.source_run('123'), (tag, commit))
            jobs[1]['conclusion'] = 'failure'
            with self.assertRaisesRegex(ValueError, 'requested client archives'):
                client_archives.source_run('123')

    def test_automatic_tags_only_advance_the_product_version(self):
        tags = ['v0.9.0', 'v0.10.0', 'v2.0.0-preview.4', 'client-preview-1']
        self.assertFalse(auto_version.new_version(tags, '0.9.1'))
        self.assertFalse(auto_version.new_version(tags, '0.10.0'))
        self.assertTrue(auto_version.new_version(tags, '0.10.1'))
        self.assertTrue(auto_version.new_version(['client-preview-1'], '0.1.1'))

    def test_automatic_tag_requires_all_checks_on_the_current_default_branch(self):
        commit, branch = 'a' * 40, 'release/current+stable'
        event_directory = tempfile.TemporaryDirectory()
        self.addCleanup(event_directory.cleanup)
        event = Path(event_directory.name) / 'event.json'
        event.write_text(json.dumps({'repository': {'default_branch': branch}}))
        runs = [{'path': path, 'head_sha': commit, 'head_branch': branch, 'conclusion': 'success', 'id': index + 1}
                for index, path in enumerate(sorted(auto_version.CHECKS))]
        tags = []

        def reply(*args):
            endpoint = args[-1]
            if endpoint.endswith('git/ref/heads/release/current%2Bstable'):
                return json.dumps({'object': {'sha': commit}}).encode()
            if '/tags?' in endpoint:
                return json.dumps([tags]).encode()
            self.assertIn('branch=release%2Fcurrent%2Bstable', endpoint)
            return json.dumps([{'workflow_runs': runs}]).encode()
        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': 'owner/repo', 'GITHUB_EVENT_PATH': str(event)}),
              patch.object(auto_version.subprocess, 'check_output', return_value=commit),
              patch.object(auto_version, 'product_version', return_value='0.2.0'),
              patch.object(auto_version, 'gh', side_effect=reply)):
            self.assertEqual(auto_version.plan(), ('v0.2.0', commit, False))
            tags.append({'name': 'v0.2.0', 'commit': {'sha': commit}})
            self.assertIsNone(auto_version.plan())
            self.assertEqual(auto_version.plan(allow_existing=True), ('v0.2.0', commit, True))
            runs[0]['head_branch'] = 'other-branch'
            self.assertIsNone(auto_version.plan(allow_existing=True))
            runs[0]['head_branch'] = branch
            runs[0]['conclusion'] = 'failure'
            self.assertIsNone(auto_version.plan(allow_existing=True))

    def test_resume_dispatches_only_missing_workflows_for_existing_tag(self):
        commit, tag = 'a' * 40, 'v0.2.0'
        def reply(*args):
            endpoint = args[-1]
            if args[0] == 'workflow':
                return b''
            runs = [{'head_sha': commit, 'head_branch': tag}] if '/client.yml/' in endpoint else []
            return json.dumps([{'workflow_runs': runs}]).encode()

        with (patch.dict('os.environ', {'GITHUB_REPOSITORY': 'owner/repo'}),
              patch.object(auto_version, 'plan', return_value=(tag, commit, True)),
              patch.object(auto_version, 'release_notes', return_value='Release notes\n'),
              patch.object(auto_version, 'draft', return_value={'draft': True}),
              patch.object(auto_version, 'gh', side_effect=reply) as gh):
            auto_version.publish_version()
            dispatched = [call.args for call in gh.call_args_list if call.args[0] == 'workflow']
            self.assertEqual(dispatched, [('workflow', 'run', workflow, '--ref', tag, *inputs)
                                          for workflow, inputs in auto_version.WORKFLOWS.items() if workflow != 'client.yml'])

    def test_tag_matches_shared_product_version(self):
        tag = 'v' + version.product_version()
        self.assertEqual(version.validate_tag(tag), tag)
        self.assertEqual(version.validate_tag(tag + '-preview.2', preview=True), tag)
        for invalid in (tag + '-preview.2', 'client-' + tag, 'v00.1.1', tag + '.1'):
            with self.subTest(tag=invalid), self.assertRaises(ValueError):
                version.validate_tag(invalid)

    def test_staging_cannot_replace_existing_assets_or_publish_preview(self):
        with tempfile.TemporaryDirectory() as directory:
            asset = Path(directory) / 'asset.zip'
            asset.write_bytes(b'fixture')
            with (patch.object(stable, 'draft', return_value={'assets': [{'name': asset.name}]}),
                  patch.object(stable, 'gh') as gh):
                with self.assertRaisesRegex(ValueError, 'already exists'):
                    stable.upload_assets('v0.1.1', [asset])
                gh.assert_not_called()
            with (patch.dict('os.environ', {'GITHUB_REPOSITORY': 'owner/repo'}),
                  patch.object(stable, 'gh', return_value=json.dumps([[{
                      'tag_name': 'v0.1.1', 'draft': False, 'prerelease': True}]]).encode())):
                with self.assertRaisesRegex(ValueError, 'stable draft'):
                    stable.draft('v0.1.1')

    def test_stage_resumes_only_matching_assets(self):
        with tempfile.TemporaryDirectory() as directory:
            asset = Path(directory) / 'asset.zip'
            asset.write_bytes(b'fixture')
            existing = dict(name=asset.name, state='uploaded', size=asset.stat().st_size,
                            digest='sha256:' + file_sha256(asset))
            with (patch.object(stable, 'draft', return_value={'assets': [existing]}),
                  patch.object(stable, 'gh') as gh):
                stable.upload_assets('v0.1.1', [asset])
                gh.assert_not_called()

    def test_stable_release_dispatch_and_manual_selection_share_the_default_branch(self):
        tag, commit, branch = 'v0.2.0', 'a' * 40, 'release/default'
        with tempfile.TemporaryDirectory() as directory:
            event = Path(directory) / 'event.json'
            event.write_text(json.dumps({'repository': {'default_branch': branch}}))
            asset = Path(directory) / 'asset.zip'
            asset.write_bytes(b'fixture')
            existing = dict(name=asset.name, state='uploaded', size=asset.stat().st_size,
                            digest='sha256:' + file_sha256(asset))
            env = dict(GITHUB_ACTIONS='true', GITHUB_EVENT_PATH=str(event), GITHUB_REF=f'refs/heads/{branch}')
            with (patch.dict('os.environ', env), patch.object(stable, 'tagged_commit', return_value=commit) as lookup,
                  patch.object(stable, 'draft', return_value={'assets': [existing]}),
                  patch.object(stable, 'publication_ready', return_value=True),
                  patch.object(stable, 'gh') as gh):
                stable.upload_assets(tag, [asset], schedule=True)
                gh.assert_called_once_with('workflow', 'run', 'stable-release.yml', '--ref', branch, '-f', f'version={tag}')
                self.assertEqual(stable.context(tag), (tag, commit))
                with patch.dict('os.environ', {'GITHUB_REF': 'refs/heads/main'}):
                    with self.assertRaisesRegex(ValueError, 'from the default branch'):
                        stable.context(tag)
                arguments = ['stable', 'publish', '--sdk', directory, '--tag', tag, '--commit', commit]
                with patch('sys.argv', arguments), patch.object(stable, 'publish') as publish:
                    stable.main()
                    publish.assert_called_once_with(Path(directory), tag)
                    lookup.return_value = 'b' * 40
                    with patch('sys.stderr'), self.assertRaises(SystemExit) as failure:
                        stable.main()
                    self.assertEqual(failure.exception.code, 2)
                    publish.assert_called_once()

    def test_empty_linux_tag_uses_the_selected_release_tag(self):
        with (patch('sys.argv', ['stable', 'stage-linux', 'signed-client', '--tag', '']),
              patch.object(stable, 'stage_linux') as stage):
            stable.main()
        stage.assert_called_once_with(Path('signed-client'), None)

    def test_published_release_accepts_signed_supplement_without_redispatch(self):
        with tempfile.TemporaryDirectory() as directory:
            asset = Path(directory) / client_manifest.LINUX_SIGNATURE
            asset.write_bytes(b'fixture')
            existing = dict(name=asset.name, state='uploaded', size=asset.stat().st_size,
                            digest='sha256:' + file_sha256(asset))
            with (patch.object(stable, 'draft', side_effect=[{'draft': False, 'assets': []}, {'assets': [existing]}]),
                  patch.object(stable, 'gh') as gh):
                stable.upload_assets('v0.1.1', [asset], schedule=True, allow_published=True)
                gh.assert_called_once_with('release', 'upload', 'v0.1.1', str(asset))

    def test_publish_rejects_missing_client_assets(self):
        with (patch.object(stable, 'draft', return_value={'id': 1, 'draft': True}),
              patch.dict('os.environ', {'GITHUB_REPOSITORY': 'owner/repo'}),
              patch.object(stable, 'gh', return_value=b'[]') as gh):
            with self.assertRaisesRegex(ValueError, 'missing verified assets'):
                stable.publish(Path('unused'), 'v0.1.1')
            gh.assert_called_once_with('api', 'repos/owner/repo/releases/1/assets?per_page=100')

    def test_complete_draft_uploads_sdk_and_publishes_only_after_confirmation(self):
        with tempfile.TemporaryDirectory() as directory:
            sdk = Path(directory)
            archive = sdk / 'ekdys-plugin-sdk-0.1.1.tgz'
            archive.write_bytes(b'verified sdk')
            names = [name for platform in PREVIEW_ASSETS for name in stable.client_assets(platform, 'v0.1.1')]
            assets = [dict(name=name, state='uploaded', size=1, digest='sha256:' + 'a' * 64) for name in names]
            uploaded = assets + [dict(name=archive.name, state='uploaded', size=archive.stat().st_size,
                                      digest='sha256:' + file_sha256(archive))]
            with (patch.object(stable, 'draft', return_value={'id': 1, 'draft': True}),
                  patch.dict('os.environ', {'GITHUB_REPOSITORY': 'owner/repo'}),
                  patch.object(stable, 'refresh_latest') as refresh,
                  patch.object(stable, 'upload_assets') as stage,
                  patch.object(stable, 'gh', side_effect=[json.dumps(assets).encode(), json.dumps(uploaded).encode(), b'']) as gh):
                stable.publish(sdk, 'v0.1.1')
                stage.assert_called_once_with('v0.1.1', (archive,))
                refresh.assert_called_once_with('v0.1.1', 1)
                self.assertEqual(gh.call_args.args, ('release', 'edit', 'v0.1.1', '--draft=false', '--prerelease=false', '--latest'))

    def test_product_publication_accepts_only_current_versioned_asset_names(self):
        tag = 'v0.1.1'
        mobile = set(stable.client_assets('ios', tag) + stable.client_assets('android', tag))
        dmg = set(stable.client_assets('macos', tag))
        installer = set(stable.client_assets('windows', tag))
        linux = set(stable.client_assets('linux', tag))
        signed = versioned_client_asset(PREVIEW_ASSETS['linux'], tag)
        signed_linux = {client_manifest.receipt_name(signed), client_manifest.LINUX_SIGNATURE, signed}
        self.assertTrue(stable.publication_ready(tag, mobile | dmg | installer | linux))
        self.assertTrue(stable.publication_ready(tag, mobile | dmg | installer | signed_linux))
        self.assertFalse(stable.publication_ready(tag, mobile | dmg | linux | {'ekdys-0.1.1-windows-x64-preview.zip', 'windows.json'}))
        self.assertFalse(stable.publication_ready(tag, mobile | installer | linux | {'ekdys-0.1.1-macos-arm64.zip', 'macos.json'}))
        self.assertFalse(stable.publication_ready(
            tag, mobile | dmg | installer | (signed_linux - {client_manifest.LINUX_SIGNATURE})))

    def test_latest_manifest_folds_staging_json_and_preserves_exact_linux_signature(self):
        source, tag = 'a' * 40, 'v0.1.1'
        assets, files = [], {}

        def asset(name, payload):
            payload = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
            files[name] = payload
            row = dict(name=name, state='uploaded', size=len(payload),
                       digest='sha256:' + sha256(payload).hexdigest())
            assets.append(row)
            return dict(artifact=name, bytes=row['size'], sha256=row['digest'][7:])

        def read(row):
            return files[row['name']]

        for platform in PREVIEW_ASSETS:
            name, receipt = stable.client_assets(platform, tag)
            item = asset(name, platform.encode())
            asset(receipt, dict(**item, source_revision=source, platform=platform))
        signed = versioned_client_asset(PREVIEW_ASSETS['linux'], tag)
        item = asset(signed, b'signed archive')
        item['artifact'] = PREVIEW_ASSETS['linux']
        original = (json.dumps(dict(**item, source_revision=source, platform='linux'), indent=3) + '\n').encode()
        asset(client_manifest.receipt_name(signed), original)
        asset(client_manifest.LINUX_SIGNATURE, bytes(range(64)))
        cli = asset('ekdys-cli-0.1.1-linux-x64.tar.gz', b'cli archive')
        asset(client_manifest.CLI_RECEIPT, dict(version='0.1.1', sourceRevision=source, archives=[cli]))
        before, staged = client_manifest.assemble(tag, assets, read)
        records = {record['artifact']: record for record in json.loads(before)['assets']}
        self.assertEqual(records[signed]['signed_receipt'].encode(), original)
        self.assertEqual(bytes.fromhex(records[signed]['signature']), bytes(range(64)))
        self.assertEqual(records[cli['artifact']]['source_revision'], source)
        self.assertEqual(len(records), 7)
        asset('latest.json', before)
        for receipt in staged:
            assets.remove(receipt)
        self.assertEqual(client_manifest.assemble(tag, assets, read), (before, []))
        with self.assertRaisesRegex(ValueError, 'does not match'):
            next(row for row in assets if row['name'] == signed)['digest'] = 'sha256:' + 'b' * 64
            client_manifest.assemble(tag, assets, read)

    def test_linux_receipt_requires_independent_signature_and_exact_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            archive = root / PREVIEW_ASSETS['linux']
            archive.write_bytes(b'synthetic archive')
            digest = file_sha256(archive)
            receipt = root / 'artifact.json'
            receipt.write_text(json.dumps(dict(source_revision='a' * 40, flutter_revision=stable.FLUTTER_REVISION,
                                               platform='linux', artifact=archive.name,
                                               bytes=archive.stat().st_size, sha256=digest)))
            key = root / 'synthetic-key.pem'
            subprocess.run(['openssl', 'genpkey', '-algorithm', 'ED25519', '-out', str(key)], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            public = subprocess.check_output(['openssl', 'pkey', '-in', str(key), '-pubout', '-outform', 'DER'])[-32:].hex()
            signature = subprocess.check_output(['openssl', 'pkeyutl', '-sign', '-rawin', '-inkey', str(key),
                                                 '-in', str(receipt)]).hex()
            env = {'LINUX_RELEASE_SHA256': digest, 'LINUX_RELEASE_PUBLIC_KEY': public, 'LINUX_RELEASE_SIGNATURE': signature}
            with (patch.dict('os.environ', env), patch.object(stable, 'context', return_value=('v0.1.1', 'a' * 40)),
                  patch.object(stable, 'upload_assets') as stage):
                stable.stage_linux(root)
                self.assertEqual(stage.call_count, 1)
                archive.write_bytes(b'changed archive')
                with self.assertRaisesRegex(ValueError, 'differs'):
                    stable.stage_linux(root)
                self.assertEqual(stage.call_count, 1)
