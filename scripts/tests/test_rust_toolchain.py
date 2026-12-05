"""Check exact tool selection, failure and recovery without installed Rust tools."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts import ROOT
from scripts.benchmarks import execution as bench_m1
from scripts.ekdys_tools import rust_toolchain
from scripts.tests.toolchain_fixture import installed_toolchain


@unittest.skipUnless(os.name == "posix", "tool selection requires POSIX process cleanup")
class RustToolchainTests(unittest.TestCase):
    def test_artifacts_follow_the_target_directory_used_by_workspace_cargo(self):
        for environment, expected in (
            ({}, ROOT / "target"),
            ({"CARGO_TARGET_DIR": ".cache/alternate"}, ROOT / ".cache/alternate"),
            ({"CARGO_TARGET_DIR": "/private/build"}, Path("/private/build")),
        ):
            with self.subTest(environment=environment):
                self.assertEqual(rust_toolchain.cargo_target_dir(environment), expected)

    def test_exact_toolchain_overrides_stale_path_and_fails_closed_before_recovery(self):
        cargo_source = (
            "import json, os, subprocess\n"
            "rustc = subprocess.check_output(['rustc'], text=True).strip()\n"
            "print(json.dumps({key: os.environ[key] for key in "
            "('CARGO','RUSTC','RUSTDOC','RUSTFMT','RUSTUP_TOOLCHAIN')} | {'child_rustc': rustc}))\n"
        )
        with tempfile.TemporaryDirectory(prefix="ekdys-rust-toolchain-test-") as temporary:
            directory = Path(temporary)
            (directory / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
            binary = installed_toolchain(directory, cargo_source)
            (binary / "rustc").write_text(
                f"#!{sys.executable}\n"
                "import os, sys\n"
                "loader = 'DYLD_FALLBACK_LIBRARY_PATH' if sys.platform == 'darwin' else 'LD_LIBRARY_PATH'\n"
                f"if os.environ.get(loader, '').split(os.pathsep)[0] != {str(binary.parent / 'lib')!r}:\n"
                "    raise SystemExit('compiler runtime library path is missing')\n"
                "print('selected compiler')\n"
            )
            # Simulate a different rustc/cargo earlier in the caller's PATH.
            stale = directory / "stale"
            stale.mkdir()
            for tool in ("cargo", "rustc"):
                path = stale / tool
                path.write_text(f"#!{sys.executable}\nraise SystemExit(9)\n")
                path.chmod(0o700)
            inherited = {**os.environ, "PATH": str(stale) + os.pathsep + str(directory),
                         "CARGO": str(stale / "cargo"), "RUSTC": str(stale / "rustc"),
                         "RUSTDOC": str(stale / "rustc"), "RUSTFMT": str(stale / "rustc"),
                         "RUSTUP_TOOLCHAIN": "old-stable"}
            original = inherited.copy()
            with patch.object(rust_toolchain, "ROOT", directory):
                observations = []
                for _ in range(2):
                    selected = rust_toolchain.rust_environment(inherited)
                    result = subprocess.run([selected["CARGO"]], env=selected, capture_output=True,
                                            text=True, timeout=5, check=True)
                    observations.append(json.loads(result.stdout))
                    self.assertEqual(result.stderr, "")
                    with self.assertRaisesRegex(RuntimeError, "lookup for cargo failed with exit code 1"):
                        rust_toolchain.rust_environment({**inherited, "EKDYS_TEST_RUSTUP_MISSING": "1"})
                recovered = rust_toolchain.rust_environment(inherited)
                with self.assertRaisesRegex(RuntimeError, "rustup is required"):
                    rust_toolchain.rust_environment({**inherited, "PATH": str(stale)})
            self.assertEqual(inherited, original, "tool selection must not mutate caller environment")
            self.assertEqual(recovered["RUSTUP_TOOLCHAIN"], "1.99.1")
            for observed in observations:
                self.assertEqual(observed, {
                    "CARGO": str(binary / "cargo"), "RUSTC": str(binary / "rustc"),
                    "RUSTDOC": str(binary / "rustdoc"), "RUSTFMT": str(binary / "rustfmt"),
                    "RUSTUP_TOOLCHAIN": "1.99.1",
                    "child_rustc": "selected compiler",
                })

    def test_nonexact_configuration_is_rejected_before_rustup_and_exact_pin_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-rust-pin-test-") as temporary:
            directory = Path(temporary)
            config = directory / "rust-toolchain.toml"
            installed_toolchain(directory, "pass\n")
            environment = {**os.environ, "PATH": str(directory)}
            with patch.object(rust_toolchain, "ROOT", directory):
                with self.assertRaisesRegex(RuntimeError, "cannot read a valid"):
                    rust_toolchain.rust_environment(environment)
                config.write_text("[toolchain\n")
                with self.assertRaisesRegex(RuntimeError, "cannot read a valid"):
                    rust_toolchain.rust_environment(environment)
                for channel in ("stable", "1.99", "nightly", "1.99.1-beta.1"):
                    config.write_text(f'[toolchain]\nchannel = "{channel}"\n')
                    with patch.object(rust_toolchain, "_tool_path") as lookup:
                        with self.assertRaisesRegex(RuntimeError, "exact stable"):
                            rust_toolchain.rust_environment(environment)
                        lookup.assert_not_called()
                config.write_text('[toolchain]\nchannel = "1.99.1"\n')
                self.assertEqual(rust_toolchain.rust_environment(environment)["RUSTUP_TOOLCHAIN"], "1.99.1")

    def test_missing_selected_components_cannot_fall_back_to_old_tools_and_recovery_is_explicit(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-rust-components-test-") as temporary:
            directory = Path(temporary)
            (directory / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
            binary = installed_toolchain(directory, "pass\n")
            stale = directory / "stale"
            stale.mkdir()
            environment = {**os.environ, "PATH": str(stale) + os.pathsep + str(directory)}
            with patch.object(rust_toolchain, "ROOT", directory):
                for tool in ("rustfmt", "cargo-fmt", "cargo-clippy", "clippy-driver"):
                    with self.subTest(tool=tool):
                        selected = binary / tool
                        saved = selected.read_text()
                        (stale / tool).write_text(saved)
                        (stale / tool).chmod(0o700)
                        selected.unlink()
                        with self.assertRaisesRegex(RuntimeError, f"missing {tool}"):
                            rust_toolchain.rust_environment(environment)
                        selected.write_text(saved)
                        selected.chmod(0o700)
                        recovered = rust_toolchain.rust_environment(environment)
                        self.assertEqual(recovered["PATH"].split(os.pathsep)[0], str(binary))

    def test_runtime_library_paths_keep_rustup_defaults_and_explicit_caller_paths(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-rust-loader-test-") as temporary:
            directory = Path(temporary)
            (directory / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
            binary = installed_toolchain(directory, "pass\n")
            library = str(binary.parent / "lib")
            for platform, loader in (("darwin", "DYLD_FALLBACK_LIBRARY_PATH"), ("linux", "LD_LIBRARY_PATH")):
                for inherited in (None, "", "/synthetic/one:/synthetic/two", ":/synthetic/tail:"):
                    with self.subTest(platform=platform, inherited=inherited):
                        environment = {**os.environ, "PATH": str(directory), "HOME": "/synthetic/home"}
                        environment.pop(loader, None)
                        if inherited is not None:
                            environment[loader] = inherited
                        original = environment.copy()
                        with patch.object(rust_toolchain, "ROOT", directory), \
                                patch.object(rust_toolchain.sys, "platform", platform):
                            selected = rust_toolchain.rust_environment(environment)
                        expected = [library]
                        if inherited:
                            expected.append(inherited)
                        elif platform == "darwin":
                            expected.extend(("/synthetic/home/lib", "/usr/local/lib", "/usr/lib"))
                        self.assertEqual(selected[loader], os.pathsep.join(expected))
                        self.assertEqual(environment, original)
                        self.assertEqual(selected["HOME"], "/synthetic/home")

    def test_measurement_digest_includes_pin_and_selection_logic(self):
        for module in (bench_m1,):
            reads = []
            original = Path.read_bytes

            def record(path):
                reads.append(path)
                return original(path)

            with self.subTest(module=module.__name__):
                with patch.object(Path, "read_bytes", record):
                    digest = module.source_digest()
                self.assertEqual(len(digest), 64)
                self.assertIn(ROOT / "rust-toolchain.toml", reads)
                self.assertIn(ROOT / "scripts/ekdys_tools/rust_toolchain.py", reads)


if __name__ == "__main__":
    unittest.main()
