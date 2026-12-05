from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import plistlib
import tempfile
import unittest
from unittest.mock import patch

from scripts.build import macos_signed
from scripts.ekdys_tools.client_artifacts import check_macos_release_assets


class MacosSignedTests(unittest.TestCase):
    def test_release_resources_keep_runtime_assets_and_reject_debug_artifacts(self):
        assets = 'Contents/Frameworks/App.framework/Versions/A/Resources/flutter_assets'
        check_macos_release_assets([f'{assets}/assets/languages/index.json', f'{assets}/NOTICES.Z',
                                   f'{assets}/shaders/stretch_effect.frag', 'Contents/MacOS/ekdys-worker',
                                   'Contents/Resources/PrivacyInfo.xcprivacy'])
        for path in (f'{assets}/kernel_blob.bin', 'Contents/MacOS/Ekdys.debug.dylib',
                     'Ekdys.dSYM/Contents/Resources/DWARF/Ekdys', f'{assets}/test/source.dart'):
            with self.subTest(path=path), self.assertRaisesRegex(RuntimeError, 'Development artifact'):
                check_macos_release_assets([path])

    def test_profile_must_include_selected_certificate_and_authorize_distribution(self):
        identifier = 'com.example.client'
        certificate = b'synthetic certificate bytes'
        digest = hashlib.sha1(certificate, usedforsecurity=False).hexdigest().upper()
        profile = {
            'TeamIdentifier': ['EXAMPLE123'],
            'Entitlements': {'com.apple.developer.team-identifier': 'EXAMPLE123',
                             'com.apple.application-identifier': f'EXAMPLE123.{identifier}'},
            'ExpirationDate': datetime.now(timezone.utc).replace(tzinfo=None) + timedelta(days=1),
            'DeveloperCertificates': [certificate],
        }
        with patch.object(macos_signed, 'run', return_value=plistlib.dumps(profile)) as run:
            arguments = (Path('Ekdys.provisionprofile'), identifier, digest)
            self.assertEqual(macos_signed.profile_entitlements(*arguments, False)
                             ['com.apple.application-identifier'], f'EXAMPLE123.{identifier}')
            with self.assertRaisesRegex(ValueError, 'Developer ID provisioning profile'):
                macos_signed.profile_entitlements(*arguments, True)
            profile['ProvisionsAllDevices'] = True
            run.return_value = plistlib.dumps(profile)
            macos_signed.profile_entitlements(*arguments, True)
            with self.assertRaisesRegex(ValueError, 'does not include the selected signing certificate'):
                macos_signed.profile_entitlements(*arguments[:2], '0' * 40, True)

    def test_development_identity_cannot_be_selected_for_distribution(self):
        digest = 'A' * 40
        listing = f'  1) {digest} "Apple Development: Test (EXAMPLE123)"\n'.encode()
        with patch.object(macos_signed, 'run', return_value=listing):
            self.assertEqual(macos_signed.signing_identity(digest, False), digest)
            with self.assertRaisesRegex(ValueError, 'Developer ID Application'):
                macos_signed.signing_identity(digest, True)

    def test_rejected_notarization_records_receipt_and_does_not_staple(self):
        submission_id = 'synthetic-submission'
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)

            def run(*command, **_options):
                match command[:3]:
                    case ('xcrun', 'notarytool', 'submit'):
                        return json.dumps({'id': submission_id}).encode()
                    case ('xcrun', 'notarytool', 'wait'):
                        receipt = json.loads((work / 'notarization.json').read_text())
                        self.assertEqual(receipt['id'], submission_id)
                        return json.dumps({'id': submission_id, 'status': 'Invalid'}).encode()
                    case ('xcrun', 'notarytool', 'log'):
                        return b'{"issues": []}'
                self.fail(f'Unexpected command: {command[:3]}')

            with patch.object(macos_signed, 'archive_app'), patch.object(macos_signed, 'run', side_effect=run):
                with self.assertRaisesRegex(ValueError, 'did not accept notarization'):
                    macos_signed.notarize(work / 'Ekdys.app', work, work, 'synthetic-profile')
            self.assertTrue((work / 'notarization-log.json').is_file())
            self.assertEqual(json.loads((work / 'notarization.json').read_text())['status'], 'Invalid')
