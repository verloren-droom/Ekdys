"""Native preparation refuses untrusted inputs before a build or candidate exists."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts import ROOT
from scripts.build import native_release as build_native_release
from scripts.build import sqlcipher as prepare_sqlcipher


class SQLCipherPrepareTests(unittest.TestCase):
    def fixture(self, root):
        archive = root / "source.tar.gz"
        archive.write_bytes(b"synthetic authenticated source")
        selection = hashlib.sha256(archive.read_bytes()).hexdigest()
        hashes = {}
        for name, relative in prepare_sqlcipher.ARTIFACTS.items():
            path = root / "install" / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(("synthetic " + name).encode())
            hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
        receipt = root / "receipt.json"
        with patch.object(prepare_sqlcipher, "SOURCE_SHA256", selection):
            record = dict(format=1, target="aarch64-apple-darwin",
                source=prepare_sqlcipher.source_identity(), flags=prepare_sqlcipher.FLAGS,
                artifacts=hashes)
        receipt.write_text(json.dumps(record))
        return receipt, record, selection

    def test_bad_archive_existing_directory_and_unsupported_host_never_start_build(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = root / "bad-source"
            archive.write_bytes(b"not the pinned source")
            args = argparse.Namespace(output=root / "new", source_archive=archive, download=False)
            with patch.object(prepare_sqlcipher, "target", return_value="aarch64-apple-darwin"), \
                    patch.object(prepare_sqlcipher, "run") as run:
                with self.assertRaisesRegex(ValueError, "source_digest_mismatch"):
                    prepare_sqlcipher.prepare(args)
                self.assertFalse(args.output.exists())
                run.assert_not_called()
                args.output.mkdir()
                with self.assertRaisesRegex(ValueError, "must be new"):
                    prepare_sqlcipher.prepare(args)
                self.assertEqual(list(args.output.iterdir()), [])
            with patch.object(prepare_sqlcipher.sys, "platform", "linux"):
                with self.assertRaisesRegex(ValueError, "qualified macOS"):
                    prepare_sqlcipher.target()

    def test_receipt_rejects_changed_configuration_archive_and_each_artifact_then_recovers(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            receipt, record, selection = self.fixture(root)
            with patch.object(prepare_sqlcipher, "SOURCE_SHA256", selection), \
                    patch.object(prepare_sqlcipher, "target", return_value="aarch64-apple-darwin"):
                expected = prepare_sqlcipher.load_receipt(receipt)
                for field, wrong in (("format", True), ("target", "x86_64-apple-darwin"),
                        ("source", {}), ("flags", []), ("artifacts", {}), ("extra", "ignored")):
                    with self.subTest(field=field):
                        receipt.write_text(json.dumps({**record, field: wrong}))
                        with self.assertRaises(ValueError):
                            prepare_sqlcipher.load_receipt(receipt)
                        receipt.write_text(json.dumps(record))
                for path in [root / "source.tar.gz", *[root / "install" / relative
                        for relative in prepare_sqlcipher.ARTIFACTS.values()]]:
                    original = path.read_bytes()
                    path.write_bytes(original + b"changed")
                    with self.subTest(path=path.name), self.assertRaises(ValueError):
                        prepare_sqlcipher.load_receipt(receipt)
                    path.write_bytes(original)
                receipt.write_text(receipt.read_text().replace('"format": 1', '"format": 1, "format": 1'))
                with self.assertRaises(ValueError):
                    prepare_sqlcipher.load_receipt(receipt)
                receipt.write_text(json.dumps(record))
                self.assertEqual(prepare_sqlcipher.load_receipt(receipt), expected)

    def test_build_checks_receipt_before_cargo_and_changed_input_after_cargo_before_candidate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            receipt, _record, selection = self.fixture(root)
            args = argparse.Namespace(sequence="1", output=root / "candidate", native_receipt=receipt,
                sqlcipher_prefix=None, native_library_sha256=None, native_header_sha256=None,
                target_dir=root / "target")
            with patch.object(prepare_sqlcipher, "SOURCE_SHA256", selection), \
                    patch.object(prepare_sqlcipher, "target", return_value="aarch64-apple-darwin"), \
                    patch.object(build_native_release, "storage_environment") as storage, \
                    patch.object(build_native_release, "run_process_group") as cargo, \
                    patch.object(build_native_release.native_release, "prepare") as candidate:
                args.sqlcipher_prefix = root / "install"
                with self.assertRaisesRegex(ValueError, "mutually exclusive"):
                    build_native_release.build(args)
                cargo.assert_not_called()
                args.sqlcipher_prefix = None
                _, hashes = prepare_sqlcipher.load_receipt(receipt)
                storage.return_value = ({"CARGO": "/synthetic/cargo"}, hashes)
                def mutate(*_args, **_kwargs):
                    (root / "install/lib/libsqlcipher.a").write_bytes(b"changed during cargo")
                    return None, 0, False
                cargo.side_effect = mutate
                with self.assertRaisesRegex(ValueError, "differ from receipt"):
                    build_native_release.build(args)
                self.assertIn("ekdys-server/sqlcipher", cargo.call_args.args[0])
                candidate.assert_not_called()
                self.assertFalse(args.output.exists())

    def test_failed_real_configure_preserves_diagnostics_without_success_receipt(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = root / "archive"
            archive.write_bytes(b"synthetic authenticated source")
            source = root / "source"
            source.mkdir()
            configure = source / "configure"
            configure.write_text(f"#!{sys.executable}\nprint('synthetic configure failure', flush=True)\nraise SystemExit(7)\n")
            configure.chmod(0o700)
            args = argparse.Namespace(output=root / "new", source_archive=archive, download=False)
            selection = hashlib.sha256(archive.read_bytes()).hexdigest()
            with patch.object(prepare_sqlcipher, "target", return_value="aarch64-apple-darwin"), \
                    patch.object(prepare_sqlcipher, "SOURCE_SHA256", selection), \
                    patch.object(prepare_sqlcipher.shutil, "which", return_value=sys.executable), \
                    patch.object(prepare_sqlcipher.native_source, "extract_source", return_value=source):
                with self.assertRaises(prepare_sqlcipher.NativeBuildError) as failure:
                    prepare_sqlcipher.prepare(args)
                self.assertEqual(failure.exception.code, "sqlcipher_command_failed")
                self.assertEqual(failure.exception.stage, "configure")
                self.assertEqual(failure.exception.record["exit_code"], 7)
                self.assertEqual(failure.exception.record["log"], "build.log")
            self.assertIn("synthetic configure failure", (args.output / "build.log").read_text())
            self.assertEqual((args.output / "source.tar.gz").read_bytes(), archive.read_bytes())
            self.assertFalse((args.output / "receipt.json").exists())

    def test_help_and_invalid_options_need_no_target_network_or_build_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for options, expected in [(["--help"], 0), (["--unknown"], 2),
                    (["--output", str(root / "new")], 2),
                    (["--output", str(root / "new"), "--download", "--source-archive", "missing"], 2)]:
                result = subprocess.run([sys.executable, "-m", "scripts.build.sqlcipher", *options],
                    cwd=ROOT, capture_output=True, timeout=5, check=False)
                self.assertEqual(result.returncode, expected)
                self.assertEqual(list(root.iterdir()), [])

    def test_explicit_download_rejects_wrong_origin_size_encoding_and_digest_before_extracting(self):
        class Response(io.BytesIO):
            status = 200
            headers = {"Content-Length": "3"}
            def geturl(self):
                return prepare_sqlcipher.SOURCE_URL
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for index, fault in enumerate(("origin", "size", "encoding", "digest")):
                response = Response(b"bad")
                if fault == "origin":
                    response.geturl = lambda: "https://untrusted.invalid/source"
                elif fault == "size":
                    response.headers = {"Content-Length": "4"}
                elif fault == "encoding":
                    response.headers = {"Content-Length": "3", "Content-Encoding": "gzip"}
                args = argparse.Namespace(output=root / str(index), source_archive=None, download=True)
                with self.subTest(fault=fault), \
                        patch.object(prepare_sqlcipher, "target", return_value="aarch64-apple-darwin"), \
                        patch.object(prepare_sqlcipher, "SOURCE_BYTES", 3), \
                        patch.object(prepare_sqlcipher.shutil, "which", return_value=sys.executable), \
                        patch.object(prepare_sqlcipher.urllib.request, "build_opener") as opener, \
                        patch.object(prepare_sqlcipher.native_source, "extract_source") as extract, \
                        patch.object(prepare_sqlcipher, "run") as run:
                    opener.return_value.open.return_value = response
                    with self.assertRaises(ValueError):
                        prepare_sqlcipher.prepare(args)
                    extract.assert_not_called()
                    run.assert_not_called()
                    self.assertFalse((args.output / "receipt.json").exists())

    def test_chunked_download_still_requires_the_exact_pinned_size(self):
        class Response(io.BytesIO):
            status = 200
            headers = {"Transfer-Encoding": "chunked"}
            def geturl(self):
                return prepare_sqlcipher.SOURCE_URL

        with tempfile.TemporaryDirectory() as temporary, \
                patch.object(prepare_sqlcipher, "SOURCE_BYTES", 3), \
                patch.object(prepare_sqlcipher.urllib.request, "build_opener") as opener:
            for body, code in ((b"abc", None), (b"ab", "sqlcipher_download_incomplete"),
                               (b"abcd", "sqlcipher_download_size")):
                target = Path(temporary) / str(len(body))
                opener.return_value.open.return_value = Response(body)
                if code is None:
                    prepare_sqlcipher.download(target)
                    self.assertEqual(target.read_bytes(), body)
                else:
                    with self.assertRaises(prepare_sqlcipher.NativeBuildError) as failure:
                        prepare_sqlcipher.download(target)
                    self.assertEqual(failure.exception.code, code)

    def test_download_rejects_a_read_completing_after_deadline(self):
        class Response(io.BytesIO):
            status = 200
            headers = {"Content-Length": str(prepare_sqlcipher.SOURCE_BYTES)}
            def geturl(self):
                return prepare_sqlcipher.SOURCE_URL
        with tempfile.TemporaryDirectory() as temporary, \
                patch.object(prepare_sqlcipher.urllib.request, "build_opener") as opener, \
                patch.object(prepare_sqlcipher.time, "monotonic", side_effect=[0, 0, 61]):
            opener.return_value.open.return_value = Response(b"")
            with self.assertRaises(prepare_sqlcipher.NativeBuildError) as failure:
                prepare_sqlcipher.download(Path(temporary) / "source.tar.gz")
            self.assertEqual(failure.exception.code, "sqlcipher_download_timeout")
            self.assertEqual(failure.exception.stage, "download")

    def test_timeout_and_descendants_are_distinct_failures_and_cli_reports_stable_diagnostics(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with (root / "build.log").open("wb") as log:
                for result, expected in ((subprocess.TimeoutExpired(["make"], 180), "sqlcipher_command_timeout"),
                        ((None, 0, True), "sqlcipher_command_descendants")):
                    with patch.object(prepare_sqlcipher, "run_process_group") as command:
                        if isinstance(result, Exception):
                            command.side_effect = result
                        else:
                            command.return_value = result
                        with self.assertRaises(prepare_sqlcipher.NativeBuildError) as failure:
                            prepare_sqlcipher.run(["make"], root, {}, log)
                        self.assertEqual(failure.exception.code, expected)
                        self.assertEqual(failure.exception.stage, "make")
            # Failure must be visible to a real caller, with no network or build side effect.
            result = subprocess.run([sys.executable, "-m", "scripts.build.native_release",
                "--output", str(root / "candidate"), "--sequence", "0"],
                cwd=ROOT, capture_output=True, timeout=5, check=False)
            self.assertEqual(result.returncode, 1)
            record = json.loads(result.stderr)
            self.assertEqual(record["code"], "native_sequence_invalid")
            self.assertEqual(record["stage"], "select")
            self.assertTrue(record["message"])
            self.assertFalse((root / "candidate").exists())


if __name__ == "__main__":
    unittest.main()
