"""Adversarial checks for the offline media build/package trust boundary."""
import io
import gzip
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from scripts.build import media
from scripts.ekdys_tools import native_source


class MediaBuildTests(unittest.TestCase):
    def test_digest_is_checked_before_archive_parsing(self):
        with tempfile.TemporaryDirectory() as name:
            archive = Path(name) / "source.tar.xz"
            archive.write_bytes(b"not even an archive")
            with self.assertRaisesRegex(ValueError, "source_digest_mismatch"):
                native_source.verified_source(archive, "0" * 64)
            self.assertEqual(native_source.verified_source(archive, media.digest(archive.read_bytes())),
                             archive.read_bytes())

    def test_source_rejects_traversal_links_duplicate_and_expansion_before_extracting(self):
        for kind in ("traversal", "absolute", "symlink", "hardlink", "duplicate", "expansion"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as name:
                dest = Path(name)
                data = io.BytesIO()
                with tarfile.open(fileobj=data, mode="w") as archive:
                    item = tarfile.TarInfo("release/file")
                    archive.addfile(item)
                    item = tarfile.TarInfo({"traversal": "release/../escape", "absolute": "/escape"}
                                          .get(kind, "release/other"))
                    if kind in ("symlink", "hardlink"):
                        item.type = tarfile.SYMTYPE if kind == "symlink" else tarfile.LNKTYPE
                        item.linkname = "/escape"
                    if kind == "duplicate":
                        item.name = "release/file"
                    if kind == "expansion":
                        item.size = native_source.MAX_SOURCE + 1
                        # A crafted header can claim expansion without storing it.
                        archive.fileobj.write(item.tobuf())
                    else:
                        archive.addfile(item)
                with self.assertRaises((ValueError, tarfile.TarError)):
                    native_source.extract_source(data.getvalue(), dest, "release")
                self.assertEqual(list(dest.iterdir()), [])

    def test_package_is_deterministic_and_preserves_licenses_and_executable_mode(self):
        with tempfile.TemporaryDirectory() as name:
            base = Path(name)
            files = {"bin/backend": (b"synthetic executable", True),
                     "LICENSES/license.txt": (b"license text", False),
                     "component.json": (media.canonical({"runtime_admitted": False}), False)}
            first, second = base / "one.tar.gz", base / "two.tar.gz"
            media.package(files, first)
            media.package(dict(reversed(list(files.items()))), second)
            self.assertEqual(first.read_bytes(), second.read_bytes())
            with self.assertRaises(FileExistsError):
                media.package(files, first)
            with tarfile.open(first) as archive:
                self.assertEqual(archive.getmember("bin/backend").mode, 0o755)
                self.assertEqual(archive.getmember("LICENSES/license.txt").mode, 0o644)
                manifest = json.load(archive.extractfile("component.json"))
                self.assertFalse(manifest["runtime_admitted"])

    def test_build_profile_keeps_png_and_audio_video_without_network_or_gpl(self):
        p = media.read_profile()
        flags = media.configure(p)
        self.assertIn("--disable-network", flags)
        self.assertIn("--enable-zlib", flags)
        self.assertEqual(set(p["protocols"]), {"pipe", "fd"})
        self.assertTrue({"png", "mjpeg", "h264", "hevc", "vp9", "aac", "opus"} <= set(p["decoders"]))
        self.assertEqual(set(p["encoders"]), {"rawvideo", "pcm_s16le"})
        self.assertFalse(any(v in flags for v in
                             ("--enable-gpl", "--enable-nonfree", "--disable-asm")))

    def test_package_verification_requires_outer_trust_exact_target_and_intact_members(self):
        p = media.read_profile()
        with tempfile.TemporaryDirectory() as name:
            base = Path(name)
            ffmpeg, zlib = base / "ffmpeg", base / "zlib"
            ffmpeg.mkdir(); zlib.mkdir()
            for path in (ffmpeg / "COPYING.LGPLv2.1", ffmpeg / "LICENSE.md", zlib / "README"):
                path.write_text("synthetic license")
            files, _ = media.component_files(p, "macos-arm64", b"synthetic backend", {"ffmpeg": ffmpeg, "zlib": zlib})
            archive = base / "valid.tar.gz"
            media.package(files, archive)
            expected = media.digest(archive.read_bytes())
            manifest, _ = media.inspect_package(archive, expected, "macos-arm64")
            self.assertFalse(manifest["runtime_admitted"])
            # The shipped recipe must work without importing the repository.
            import subprocess
            recipe = base / "recipe"
            recipe.mkdir()
            for entry, (body, _) in files.items():
                if entry.startswith("build/"):
                    path = recipe / entry.removeprefix("build/")
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(body)
            result = subprocess.run([sys.executable, str(recipe / "media.py"), "--help"], cwd=recipe, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)
            result = subprocess.run([sys.executable, str(recipe / "media.py"), "verify",
                                     "--target", "macos-arm64", "--archive", str(archive),
                                     "--expected-sha256", expected],
                                    cwd=base, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(json.loads(result.stdout)["integrity_verified"])
            with self.assertRaisesRegex(ValueError, "package_digest_mismatch"):
                media.inspect_package(archive, "0" * 64, "macos-arm64")
            with self.assertRaisesRegex(ValueError, "package_target_or_identity_mismatch"):
                media.inspect_package(archive, expected, "linux-arm64-musl")
            files["bin/ekdys-media-backend"] = (b"tampered backend", True)
            corrupt = base / "corrupt.tar.gz"
            media.package(files, corrupt)
            with self.assertRaisesRegex(ValueError, "package_member_digest_mismatch"):
                media.inspect_package(corrupt, media.digest(corrupt.read_bytes()), "macos-arm64")

    def test_help_and_unknown_arguments_do_not_build_or_create_directories(self):
        with patch.object(media, "build", side_effect=AssertionError("must not build")):
            with self.assertRaises(SystemExit) as caught:
                media.main(["--help"])
            self.assertEqual(caught.exception.code, 0)
            with self.assertRaises(SystemExit) as caught:
                media.main(["build", "--unknown"])
            self.assertEqual(caught.exception.code, 2)

    def test_small_compressed_expansion_is_rejected_before_tar_parsing(self):
        with tempfile.TemporaryDirectory() as name:
            archive = Path(name) / "bomb.tar.gz"
            archive.write_bytes(gzip.compress(b"\0" * (media.MAX_INSTALLED + 65_537)))
            self.assertLess(archive.stat().st_size, 32_768)
            with self.assertRaisesRegex(ValueError, "package_expansion_too_large"):
                media.inspect_package(archive, media.digest(archive.read_bytes()), "macos-arm64")


if __name__ == "__main__":
    unittest.main()
