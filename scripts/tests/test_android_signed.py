from pathlib import Path
import unittest
from unittest.mock import patch

from scripts.build import android_signed


class AndroidSignedTests(unittest.TestCase):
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
