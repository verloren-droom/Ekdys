import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from scripts.build import android_signed


class AndroidSignedTests(unittest.TestCase):
    def test_candidate_requires_selected_revision_and_unchanged_runtime_bytes(self):
        from scripts.ekdys_tools.android_runtime import ABI, PROGRAMS, ACCOUNT_ADAPTER

        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary)
            candidate = source / 'unsigned.apk'
            runtime = {}
            with ZipFile(candidate, 'w') as archive:
                for program, filename in {**PROGRAMS, 'account-transport': ACCOUNT_ADAPTER}.items():
                    data = program.encode()
                    archive.writestr(f'lib/{ABI}/{filename}', data)
                    runtime[program] = hashlib.sha256(data).hexdigest()
            receipt = {'artifact': candidate.name, 'source_revision': 'a' * 40,
                       'flutter_revision': android_signed.FLUTTER_REVISION,
                       'bytes': candidate.stat().st_size, 'sha256': android_signed.file_sha256(candidate),
                       'runtime': runtime}
            receipt_path = source / 'candidate.json'
            destination = source / 'verified.apk'
            with patch.object(android_signed.subprocess, 'check_output', return_value='a' * 40 + '\n'):
                receipt_path.write_text(json.dumps(receipt))
                self.assertEqual(android_signed.load_candidate(source, destination), receipt)
                self.assertEqual(destination.read_bytes(), candidate.read_bytes())
                for field, replacement in [('source_revision', 'b' * 40), ('sha256', 'b' * 64)]:
                    receipt_path.write_text(json.dumps({**receipt, field: replacement}))
                    with self.assertRaises(ValueError):
                        android_signed.load_candidate(source, destination)
                receipt_path.write_text(json.dumps({**receipt, 'runtime': {**runtime, 'ekdys-cli': 'b' * 64}}))
                with self.assertRaisesRegex(RuntimeError, 'Android packaging changed ekdys-cli'):
                    android_signed.load_candidate(source, destination)

    def test_rejects_wrong_debug_and_missing_v2_signatures(self):
        fingerprint = 'a' * 64
        for signer, common_name, v2, expected in (
            ('b' * 64, 'Release', 'true', 'expected release signing certificate'),
            (fingerprint, 'Android Debug', 'true', 'debug signing certificate'),
            (fingerprint, 'Release', 'false', 'Signature Scheme v2'),
        ):
            signature = (f'Verified using v2 scheme (APK Signature Scheme v2): {v2}\n'
                         f'Signer #1 certificate DN: CN={common_name}, O=Android\n'
                         f'Signer #1 certificate SHA-256 digest: {signer}\n').encode()
            with self.subTest(expected=expected), patch.object(android_signed, 'run', side_effect=[None, signature]):
                with self.assertRaisesRegex(ValueError, expected):
                    android_signed.verify_apk(Path('release.apk'), Path('sdk'), Path('readelf'), fingerprint, {}, Path('.'))
