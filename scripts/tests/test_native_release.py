"""Reject implicit native runtime dependencies before creating a release candidate."""
import argparse
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts.build import native_release as build_native_release
from scripts.ekdys_tools import native_linkage
from scripts.release import native as native_release
from scripts.release.version import product_version


class NativeReleaseTests(unittest.TestCase):
    def test_mac_system_libraries_only_then_bad_linkage_rejects_before_candidate_creation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binaries = root / "binaries"
            binaries.mkdir()
            for name in native_release.NAMES:
                (binaries / name).write_bytes(b"synthetic-native-contents")
            def report(binary, dependency):
                return str(binary) + ":\n\t" + dependency + " (compatibility version 1.0.0, current version 1.0.0)\n"
            binary = binaries / "ekdys-server"
            valid = report(binary, "/usr/lib/libSystem.B.dylib")
            self.assertEqual(native_linkage.macos_dependencies(valid, binary), ["/usr/lib/libSystem.B.dylib"])
            for dependency in ("@rpath/libsqlcipher.dylib", "/tmp/libsqlcipher.dylib", "/usr/lib/../local/libevil.dylib"):
                with self.subTest(dependency=dependency), self.assertRaises(ValueError):
                    native_linkage.macos_dependencies(report(binary, dependency), binary)
            identity = json.dumps(dict(target="aarch64-apple-darwin", flavor="sqlcipher", version=product_version())).encode()
            with patch.object(native_release, "run_process_group", return_value=((identity, b""), 0, False)), \
                 patch.object(native_linkage, "inspect_output") as inspection:
                wrong_flavor = root / "wrong-flavor"
                with self.assertRaises(ValueError):
                    native_release.prepare(binaries, wrong_flavor, "1", expected_flavor="reference")
                inspection.assert_not_called()
                self.assertFalse(wrong_flavor.exists())
            with patch.object(native_release, "run_process_group", return_value=((identity, b""), 0, False)), \
                 patch.object(native_linkage.sys, "platform", "darwin"), \
                 patch.object(native_linkage, "inspect_output", side_effect=lambda cmd: report(Path(cmd[-1]), "/tmp/libsqlcipher.dylib")):
                candidate = root / "rejected"
                with self.assertRaises(ValueError):
                    native_release.prepare(binaries, candidate, "1")
                self.assertFalse(candidate.exists())

    def test_linux_musl_rejects_dynamic_loading_and_native_input_mismatch_never_builds(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = root / "ekdys-server"
            program.write_bytes(b"synthetic ELF")
            with patch.object(native_linkage.sys, "platform", "linux"), \
                 patch.object(native_linkage.shutil, "which", return_value="/usr/bin/readelf"):
                for extra in ("NEEDED libsqlcipher.so", "INTERP /lib/ld-musl-aarch64.so.1"):
                    with self.subTest(extra=extra), \
                         patch.object(native_linkage, "inspect_output", return_value="ELF file type is EXEC\n" + extra), \
                         self.assertRaises(ValueError):
                        native_linkage.verify(root, [program.name], "aarch64-unknown-linux-musl")
                with patch.object(native_linkage, "inspect_output", return_value="ELF file type is EXEC\nThere is no dynamic section in this file.\n"):
                    self.assertEqual(native_linkage.verify(root, [program.name], "aarch64-unknown-linux-musl")["dependencies"], {program.name: []})
            args = argparse.Namespace(sequence="1", output=root / "candidate", sqlcipher_prefix=root / "native",
                                      native_library_sha256="1" * 64, native_header_sha256="2" * 64,
                                      target_dir=root / "target")
            with patch.object(build_native_release, "storage_environment", return_value=({}, dict(native_library="3" * 64, native_header="2" * 64))), \
                 patch.object(build_native_release, "run_process_group") as process:
                with self.assertRaises(ValueError):
                    build_native_release.build(args)
                process.assert_not_called()
                self.assertFalse(args.output.exists())
