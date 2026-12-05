"""Local packaging refuses replacement and preserves its trusted input."""
import hashlib
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

from scripts.build import worker_macos as packaging


@unittest.skipUnless(sys.platform == "darwin", "macOS codesign artifact check")
class WorkerPackageTests(unittest.TestCase):
    def test_source_and_existing_candidate_survive_refusal_then_new_bundle_verifies(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-worker-package-") as temporary:
            root = Path(temporary)
            source = root / "trusted-executable"
            shutil.copyfile("/usr/bin/true", source)
            source.chmod(0o700)
            before = hashlib.sha256(source.read_bytes()).hexdigest()
            alias = root / "alias"
            alias.symlink_to(source)
            refused = root / "Refused.app"
            with self.assertRaises(OSError):
                packaging.package(alias, refused)
            self.assertFalse(refused.exists())
            bundle = root / "Worker.app"
            first = packaging.package(source, bundle)
            self.assertEqual(first["source_sha256"], before)
            self.assertTrue(first["strict_signature_verified"])
            self.assertFalse(first["worker_executed"])
            signed = Path(first["executable"]).read_bytes()
            with self.assertRaises(FileExistsError):
                packaging.package(source, bundle)
            self.assertEqual(Path(first["executable"]).read_bytes(), signed)
            second = packaging.package(source, root / "Recovery.app")
            self.assertTrue(second["strict_signature_verified"])
            self.assertEqual(hashlib.sha256(source.read_bytes()).hexdigest(), before)
            self.assertEqual(os.stat(bundle).st_mode & 0o777, 0o700)
