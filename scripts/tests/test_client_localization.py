"""The normal client entry can consume or refresh its generated messages."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts.ekdys_tools import client_localization as localization


class ClientLocalizationTest(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()

        def staged(path):
            return root / path.relative_to(localization.ROOT)

        compiler = [staged(path) for path in localization.COMPILER]
        for source, target in zip(localization.COMPILER, compiler, strict=True):
            target.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(source, target)
        app = staged(localization.APP)
        self.output = staged(localization.OUTPUT)
        self.source = app / "i18n/en/common.json"
        self.source.parent.mkdir(parents=True)
        self.source.write_text('{"languageName":"English","title":"Tasks"}')
        self.enterContext(patch.multiple(
            localization, ROOT=root, APP=app, COMPILER=compiler, GENERATOR=compiler[0], OUTPUT=self.output,
        ))

    def test_unchanged_inputs_need_no_node_and_corruption_is_repaired(self):
        localization.prepare_localization()
        original = self.output.read_bytes()
        with patch.object(subprocess, "run") as run:
            localization.prepare_localization()
            run.assert_not_called()
        for corrupted in (original[:-10], original.replace(b"Tasks", b"Other")):
            self.output.write_bytes(corrupted)
            localization.prepare_localization()
            self.assertEqual(self.output.read_bytes(), original)

    def test_compiler_or_source_changes_are_seen_even_without_timestamp_changes(self):
        localization.prepare_localization()
        original = self.output.read_bytes()
        path = localization.COMPILER[-1]
        before = path.stat()
        with path.open("a") as compiler:
            compiler.write("\n// changed\n")
        os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
        localization.prepare_localization()
        self.assertNotEqual(self.output.read_bytes(), original)
        before = self.source.stat()
        self.source.write_text(self.source.read_text().replace("Tasks", "Other"))
        os.utime(self.source, ns=(before.st_atime_ns, before.st_mtime_ns))
        localization.prepare_localization()
        self.assertIn(b"Other", self.output.read_bytes())

    def test_edits_during_compilation_are_not_certified(self):
        run = subprocess.run

        def edit_after_build(*args, **kwargs):
            result = run(*args, **kwargs)
            self.source.write_text(self.source.read_text().replace("Tasks", "Later"))
            return result

        with patch.object(subprocess, "run", side_effect=edit_after_build):
            with self.assertRaisesRegex(RuntimeError, "changed during compilation"):
                localization.prepare_localization()
        localization.prepare_localization()
        self.assertIn(b"Later", self.output.read_bytes())
