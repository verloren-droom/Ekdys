"""The plugin build entry point and the Rust installer agree on public resource budgets."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from scripts import ROOT
from scripts.ekdys_tools.plugin_archive import MIB, resource_packs
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir


PACK = ["node", ROOT / "sdk/ts/dist/ekdys-plugin.mjs", "pack"]


class PluginArchiveTests(unittest.TestCase):
    def assert_rejected(self, source):
        output = source.parent / "rejected"
        result = subprocess.run([*PACK, source, output], cwd=ROOT, capture_output=True, timeout=20)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())

    def test_sdk_only_packs_the_declared_javascript_entry(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source"
            source.mkdir()
            fixture = ROOT / "tests/fixtures/plugins/probe-js"
            fields = json.loads((fixture / "plugin.json").read_bytes())
            script = (fixture / "plugin.js").read_bytes()
            (source / "plugin.js").write_bytes(script)
            (source / "plugin.lua").write_text("-- unrelated file")
            path = source / "plugin.json"
            path.write_text(json.dumps({**fields, "main": "plugin.lua"}))
            self.assert_rejected(source)
            manifest = json.dumps({**fields, "resources": []}).encode()
            path.write_bytes(manifest)
            output = root / "output"
            result = subprocess.run([*PACK, source, output],
                                    cwd=ROOT, check=True, capture_output=True, timeout=20)
            archive = output / "ekdys-plugin.tar.gz"
            receipt = json.loads(result.stdout)
            self.assertEqual({path.name for path in output.iterdir()}, {"plugin.json", "plugin.js", archive.name})
            self.assertEqual((output / "plugin.json").read_bytes(), manifest)
            self.assertEqual(receipt["archiveSha256"], hashlib.sha256(archive.read_bytes()).hexdigest())
            cli = cargo_target_dir(os.environ) / "debug/ekdys-cli"
            destination = root / "installed"
            subprocess.run([cli, "package", "install", "local", archive, destination,
                            receipt["sha256"], "--archive", receipt["archiveSha256"]],
                           cwd=ROOT, check=True, capture_output=True, timeout=20)
            self.assertEqual((destination / "plugin.js").read_bytes(), script)
            self.assertFalse((destination / "plugin.lua").exists())
            subprocess.run([cli, "package", "verify", destination, receipt["sha256"]],
                           cwd=ROOT, check=True, capture_output=True, timeout=20)

    def test_auto_split_and_repack_existing_output_and_rust_verification(self):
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
            first.write_bytes(os.urandom(10 * MIB + 23))
            second.write_bytes(b"b" * (MIB + 5))
            output = root / "output"
            build = [*PACK, source, output]
            result = subprocess.run(build, cwd=ROOT, check=True, capture_output=True, timeout=20)
            receipt = json.loads(result.stdout)
            archive = output / "ekdys-plugin.tar.gz"
            with archive.open("rb") as stored:
                archive_hash = hashlib.file_digest(stored, "sha256").hexdigest()
            self.assertEqual(receipt["archiveSha256"], archive_hash)
            manifest = (output / "plugin.json").read_bytes()
            metadata = json.loads(manifest)
            self.assertEqual([r["bytes"] for r in metadata["resources"]], [10 * MIB + 23, MIB + 5])
            self.assertGreater(archive.stat().st_size, 10 * MIB)
            self.assertEqual(metadata["resourcePacks"]["bytes"], 8 * MIB)
            self.assertEqual(list(resource_packs(metadata)), ["resources-0.bin", "resources-1.bin"])
            self.assertFalse((output / "resources.idx").exists())
            cli = cargo_target_dir(os.environ) / "debug/ekdys-cli"
            destination = root / "installed"
            subprocess.run([cli, "package", "install", "local", archive, destination,
                            receipt["sha256"], "--archive", receipt["archiveSha256"]], cwd=ROOT, check=True,
                           capture_output=True, timeout=20)
            payload = first.read_bytes() + second.read_bytes()
            self.assertEqual(b"".join((destination / part).read_bytes() for part in resource_packs(metadata)), payload)
            index = (destination / "resources.idx").read_bytes()
            leaves = b"".join(hashlib.sha256(payload[i:i+65536]).digest()
                              for i in range(0, len(payload), 65536))
            root_page = b"".join(hashlib.sha256(leaves[i:i+4096]).digest()
                                 for i in range(0, len(leaves), 4096))
            self.assertEqual(index, leaves + root_page)
            self.assertEqual(hashlib.sha256(root_page).hexdigest(), metadata["resourcePacks"]["indexSha256"])
            repacked = root / "repacked"
            result = subprocess.run([*PACK, output, repacked], cwd=ROOT, check=True, capture_output=True, timeout=20)
            self.assertEqual(json.loads(result.stdout), receipt)
            smaller = root / "smaller"
            subprocess.run([*PACK, output, smaller, "--pack-size-mib", "1"],
                           cwd=ROOT, check=True, capture_output=True, timeout=20)
            updated = json.loads((smaller / "plugin.json").read_bytes())
            parts = list(resource_packs(updated))
            self.assertEqual(len(parts), 12)
            self.assertEqual(updated["resourcePacks"]["indexSha256"], metadata["resourcePacks"]["indexSha256"])
            self.assertEqual(b"".join((smaller / part).read_bytes() for part in parts), payload)
            duplicate = subprocess.run(build, cwd=ROOT, capture_output=True, timeout=20)
            self.assertNotEqual(duplicate.returncode, 0)
            self.assertEqual(duplicate.stdout, b"")
            with archive.open("rb") as stored:
                self.assertEqual(hashlib.file_digest(stored, "sha256").hexdigest(), archive_hash)
            third = resources / "third.bin"
            third.write_bytes(b"")
            self.assert_rejected(source)
            self.assertEqual(list(root.glob(".ekdys-plugin-*")), [])
            (smaller / "resources-10.bin").unlink()
            self.assert_rejected(smaller)
            self.assertEqual(list(root.glob(".ekdys-plugin-*")), [])

    def test_repack_verifies_declared_resource_bytes(self):
        with tempfile.TemporaryDirectory() as temp:
            built = Path(temp) / "built"
            built.mkdir()
            (built / "plugin.js").write_text("void 0")
            data = b"example"
            resource = {"name": "logo.svg", "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
            manifest = json.loads((ROOT / "tests/fixtures/plugins/widget-js/plugin.json").read_bytes())
            manifest["resources"] = [resource]
            manifest["resourcePacks"] = {"bytes": 8 * MIB, "indexSha256": hashlib.sha256(
                hashlib.sha256(data).digest()).hexdigest()}
            (built / "plugin.json").write_text(json.dumps(manifest))
            binary = built / "resources-0.bin"
            binary.write_bytes(data)
            output = Path(temp) / "packed"
            subprocess.run([*PACK, built, output], cwd=ROOT, check=True, capture_output=True, timeout=20)
            self.assertEqual((output / "resources-0.bin").read_bytes(), data)
            for changed in (b"Example", data + b"x", data[:-1]):
                binary.write_bytes(changed)
                self.assert_rejected(built)

    def test_manifest_must_be_utf8(self):
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / "source"
            source.mkdir()
            manifest = (ROOT / "tests/fixtures/plugins/widget-js/plugin.json").read_text()
            (source / "plugin.json").write_text(manifest, encoding="utf-16")
            (source / "plugin.js").write_text("// synthetic entry", encoding="utf-8")
            self.assert_rejected(source)
