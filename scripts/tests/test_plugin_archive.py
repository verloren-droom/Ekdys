"""The plugin build entry point and the Rust installer agree on public resource budgets."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from scripts import ROOT
from scripts.build.plugin import package_files
from scripts.ekdys_tools.plugin_archive import RESOURCE_BYTES, write_archive
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir


class PluginArchiveTests(unittest.TestCase):
    def test_lua_entry_is_used_for_build_install_and_verify(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source"
            source.mkdir()
            fixture = ROOT / "tests/fixtures/plugins/probe-js/plugin.json"
            fields = json.loads(fixture.read_text())
            fields.update(entry="plugin.lua", resources=[])
            manifest = json.dumps(fields)
            (source / "plugin.json").write_text(manifest)
            script = b"-- synthetic entry for package verification"
            (source / "plugin.lua").write_bytes(script)
            (source / "plugin.js").write_text("wrong entry")
            output = root / "output"
            result = subprocess.run([sys.executable, "-m", "scripts.build.plugin", source, output],
                                    cwd=ROOT, check=True, capture_output=True, timeout=20)
            archive = output / "ekdys-plugin.tar.gz"
            receipt = json.loads(result.stdout)
            self.assertEqual({path.name for path in output.iterdir()}, {"plugin.json", "plugin.lua", archive.name})
            self.assertEqual((output / "plugin.json").read_bytes(), manifest.encode())
            self.assertEqual(receipt["archiveSha256"], hashlib.sha256(archive.read_bytes()).hexdigest())
            cli = cargo_target_dir(os.environ) / "debug/ekdys-cli"
            destination = root / "installed"
            subprocess.run([cli, "package", "install", "local", archive, destination,
                            receipt["sha256"], "--archive", receipt["archiveSha256"]],
                           cwd=ROOT, check=True, capture_output=True, timeout=20)
            self.assertEqual((destination / "plugin.lua").read_bytes(), script)
            self.assertFalse((destination / "plugin.js").exists())
            subprocess.run([cli, "package", "verify", destination, receipt["sha256"]],
                           cwd=ROOT, check=True, capture_output=True, timeout=20)

    def test_resource_limits_existing_output_and_rust_verification(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source"
            resources = source / "resources"
            resources.mkdir(parents=True)
            fixture = ROOT / "tests/fixtures/plugins/widget-js"
            for name in ("plugin.json", "plugin.js"):
                shutil.copyfile(fixture / name, source / name)
            first = resources / "first.bin"
            second = resources / "second.bin"
            first.write_bytes(b"a" * RESOURCE_BYTES)
            second.write_bytes(b"b" * RESOURCE_BYTES)
            output = root / "output"
            build = [sys.executable, "-m", "scripts.build.plugin", source, output]
            result = subprocess.run(build, cwd=ROOT, check=True, capture_output=True, timeout=20)
            receipt = json.loads(result.stdout)
            archive = output / "ekdys-plugin.tar.gz"
            with archive.open("rb") as stored:
                archive_hash = hashlib.file_digest(stored, "sha256").hexdigest()
            self.assertEqual(receipt["archiveSha256"], archive_hash)
            manifest = (output / "plugin.json").read_bytes()
            self.assertEqual([r["bytes"] for r in json.loads(manifest)["resources"]], [RESOURCE_BYTES] * 2)
            cli = cargo_target_dir(os.environ) / "debug/ekdys-cli"
            destination = root / "installed"
            subprocess.run([cli, "package", "install", "local", archive, destination,
                            receipt["sha256"], "--archive", receipt["archiveSha256"]], cwd=ROOT, check=True,
                           capture_output=True, timeout=20)
            with (destination / "resources.bin").open("rb") as installed:
                self.assertEqual(installed.read(RESOURCE_BYTES), first.read_bytes())
                self.assertEqual(installed.read(RESOURCE_BYTES), second.read_bytes())
                self.assertEqual(installed.read(1), b"")
            duplicate = subprocess.run(build, cwd=ROOT, capture_output=True, timeout=20)
            self.assertNotEqual(duplicate.returncode, 0)
            self.assertEqual(duplicate.stdout, b"")
            with self.assertRaises(FileExistsError):
                write_archive(archive, {})
            with archive.open("rb") as stored:
                self.assertEqual(hashlib.file_digest(stored, "sha256").hexdigest(), archive_hash)
            third = resources / "third.bin"
            third.write_bytes(b"x")
            with self.assertRaises(ValueError):
                package_files(source)
            third.unlink()
            with first.open("ab") as larger:
                larger.write(b"x")
            with self.assertRaises(ValueError):
                package_files(source)

    def test_repack_verifies_declared_resource_bytes(self):
        with tempfile.TemporaryDirectory() as temp:
            built = Path(temp)
            (built / "plugin.js").write_text("void 0")
            data = b"example"
            resource = {"name": "logo.svg", "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
            (built / "plugin.json").write_text(json.dumps({"entry": "plugin.js", "resources": [resource]}))
            binary = built / "resources.bin"
            binary.write_bytes(data)
            self.assertEqual(package_files(built)["resources.bin"], data)
            for changed in (b"Example", data + b"x", data[:-1]):
                binary.write_bytes(changed)
                with self.assertRaises(ValueError):
                    package_files(built)

    def test_manifest_must_be_utf8(self):
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp)
            (source / "plugin.json").write_text('{"entry":"plugin.js"}', encoding="utf-16")
            (source / "plugin.js").write_text("// synthetic entry", encoding="utf-8")
            with self.assertRaises(UnicodeDecodeError):
                package_files(source)
