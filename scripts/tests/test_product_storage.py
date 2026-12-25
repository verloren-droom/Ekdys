"""Native preparation cannot run tests or conceal stage and cleanup failures."""
import contextlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts.build import sqlcipher as prepare_sqlcipher
from scripts.checks import product_storage as product


@unittest.skipUnless(os.name == "posix", "native checks own POSIX process groups")
class ProductStorageTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-product-check-test-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.stdout = self.enterContext(tempfile.TemporaryFile(mode="w+", encoding="utf-8"))
        self.stderr = self.enterContext(tempfile.TemporaryFile(mode="w+", encoding="utf-8"))
        self.enterContext(contextlib.redirect_stdout(self.stdout))
        self.enterContext(contextlib.redirect_stderr(self.stderr))

    def read(self, stream):
        stream.flush()
        stream.seek(0)
        return stream.read()

    def test_startup_fixtures_have_exclusive_worker_time_without_filtering_tests(self):
        commands = product.acceptance_commands({"CARGO": "cargo"}, self.root)
        startup, = [command for command in commands if "startup" in command]
        self.assertEqual(startup[startup.index("--") + 1:], ["--test-threads=1", "--nocapture"])

    def test_identical_worker_exports_retain_identity_and_changed_builds_stay_separate(self):
        exported = self.root / "ekdys-worker"

        def build(content):
            replacement = self.root / "export"
            replacement.write_bytes(content)
            replacement.chmod(0o700)
            replacement.replace(exported)
            return product.storage_worker(exported, self.root)

        with patch.object(product.sys, "platform", "darwin"):
            worker, expected = build(b"first")
            self.assertTrue(worker.samefile(exported))
            self.assertEqual(build(b"first"), (worker, expected))
            self.assertFalse(worker.samefile(exported))
            other, changed = build(b"second")
            self.assertNotEqual(expected, changed)
            self.assertNotEqual(worker, other)
            self.assertEqual(worker.read_bytes(), b"first")
            self.assertEqual(other.read_bytes(), b"second")
            worker.write_bytes(b"damaged")
            with self.assertRaisesRegex(RuntimeError, "product_storage_worker_changed"):
                build(b"first")
            self.assertEqual(worker.read_bytes(), b"damaged")

    def test_worker_selection_rejects_a_link_instead_of_executing_it(self):
        exported = self.root / "ekdys-worker"
        exported.write_bytes(b"worker")
        exported.chmod(0o700)
        with patch.object(product.sys, "platform", "darwin"):
            worker, _ = product.storage_worker(exported, self.root)
            worker.unlink()
            worker.symlink_to(exported)
            with self.assertRaisesRegex(RuntimeError, "storage_check_file_type"):
                product.storage_worker(exported, self.root)

    def test_other_hosts_use_the_current_executable_directly(self):
        exported = self.root / "ekdys-worker"
        exported.write_bytes(b"worker")
        with patch.object(product.sys, "platform", "linux"):
            with self.assertRaisesRegex(RuntimeError, "product_storage_worker_not_executable"):
                product.storage_worker(exported, self.root)
            exported.chmod(0o700)
            selected, checksum = product.storage_worker(exported, self.root)
        self.assertEqual(selected, exported)
        self.assertEqual(checksum, product.digest(exported))
        self.assertFalse((self.root / "acceptance-workers").exists())

    def test_prepare_only_compiles_exact_selections_and_never_claims_acceptance(self):
        cargo = self.root / "cargo"
        log = self.root / "commands.jsonl"
        cargo.write_text(f"#!{sys.executable}\n" + '''
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with Path(os.environ["EKDYS_TEST_COMMANDS"]).open("a") as log:
    log.write(json.dumps(args) + "\\n")
if args[0] == "test" and ("--no-run" not in args or "--" in args):
    raise SystemExit(19)
if args[0] == "build":
    worker = Path(__file__).with_name("ekdys-worker")
    worker.write_bytes(b"compiled worker")
    worker.chmod(0o700)
    print(json.dumps({"reason": "compiler-artifact", "target": {"name": "ekdys-worker"},
                      "profile": {"test": False}, "executable": str(worker)}))
''')
        cargo.chmod(0o700)
        environment = {**os.environ, "CARGO": str(cargo), "EKDYS_TEST_COMMANDS": str(log)}
        original = product.acceptance_commands(environment, self.root / "target/product-storage")
        arguments = ["check_product_storage.py", "--sqlcipher-prefix", str(self.root), "--prepare-only"]
        with patch.object(sys, "argv", arguments), patch.object(product, "ROOT", self.root), \
                patch.object(product, "storage_environment", return_value=(environment, {})), \
                patch.object(product.resource, "setrlimit"), patch.object(product.signal, "signal"), \
                patch.object(product, "key_handoff") as handoff, \
                patch.object(product, "run_file_failure") as failures:
            product.main()
        handoff.assert_not_called()
        failures.assert_not_called()
        actual = [json.loads(line) for line in log.read_text().splitlines()]
        self.assertEqual(len(actual), 8)
        for accepted, compiled in zip(original, actual):
            if accepted[1] == "test":
                # Preserve every Cargo selection; strip only runtime arguments.
                selections = accepted[1:accepted.index("--")] if "--" in accepted else accepted[1:]
                self.assertEqual([item for item in compiled if item != "--no-run"],
                                 [item for item in selections if item != "--no-run"])
                self.assertEqual(compiled.count("--no-run"), 1)
            else:
                self.assertEqual(compiled, accepted[1:])
        artifact, receipt = map(json.loads, self.read(self.stdout).splitlines())
        self.assertEqual(artifact["target"]["name"], "ekdys-worker")
        self.assertTrue(receipt["prepared"])
        self.assertFalse(receipt["accepted"])
        self.assertNotIn("passed", receipt)
        self.assertEqual(receipt["worker_sha256"], product.digest(self.root / "ekdys-worker"))

    def test_stage_failure_retains_diagnostics_reaps_owner_then_recovers(self):
        original_child = product.CheckProcess
        children = []

        def child(*args, **kwargs):
            owned = original_child(*args, **kwargs)
            children.append(owned)
            return owned

        with patch.object(product, "CheckProcess", side_effect=child):
            for name, source in (
                ("nonzero", "import sys; print('synthetic refusal', flush=True); sys.exit(7)"),
                ("timeout", "import time; print('synthetic pending', flush=True); time.sleep(600)"),
            ):
                with self.subTest(name=name):
                    command = [sys.executable, "-c", source]
                    if name == "timeout":
                        with self.assertRaisesRegex(RuntimeError, "storage_check_child_deadline"):
                            product.run_stage(command, os.environ, 1, 1, "accept")
                    else:
                        code, _, _ = product.run_stage(command, os.environ, 5, 1, "accept")
                        self.assertEqual(code, 7)
                    owned = children[-1]
                    self.assertIsNotNone(owned.process.returncode)
                    self.assertTrue(all(pipe.closed for pipe in (
                        owned.process.stdin, owned.process.stdout, owned.process.stderr)))
                    with self.assertRaises(ProcessLookupError):
                        os.killpg(owned.process.pid, 0)
                    recovered, _, _ = product.run_stage(
                        [sys.executable, "-c", "pass"], os.environ, 5, 2, "accept")
                    self.assertEqual(recovered, 0)
        diagnostic = self.read(self.stdout)
        self.assertIn("synthetic refusal", diagnostic)
        self.assertIn("synthetic pending", diagnostic)
        stages = [json.loads(line) for line in self.read(self.stderr).splitlines()]
        self.assertEqual([item["state"] for item in stages if item["native_stage"] == 1],
                         ["started", "failed", "started", "failed"])

    def test_cleanup_failure_after_zero_exit_does_not_emit_passed_stage(self):
        original_close = product.CheckProcess.close

        def failed_close(child):
            original_close(child)
            raise RuntimeError("synthetic_cleanup_failure")

        with patch.object(product.CheckProcess, "close", failed_close):
            with self.assertRaisesRegex(RuntimeError, "synthetic_cleanup_failure"):
                product.run_stage([sys.executable, "-c", "pass"], os.environ, 5, 1, "accept")
        stages = [json.loads(line) for line in self.read(self.stderr).splitlines()]
        self.assertEqual([item["state"] for item in stages], ["started", "failed"])

    def test_help_and_unknown_arguments_do_not_prepare_resources(self):
        with patch.object(product, "storage_environment") as environment, \
                patch.object(product.resource, "setrlimit") as limits:
            for argument, status in (("--help", 0), ("--unknown", 2)):
                with patch.object(sys, "argv", ["check_product_storage.py", argument]):
                    with self.assertRaises(SystemExit) as failure:
                        product.main()
                    self.assertEqual(failure.exception.code, status)
            environment.assert_not_called()
            limits.assert_not_called()

    def test_receipt_rejection_or_changed_native_input_cannot_start_compilation(self):
        arguments = ["check_product_storage.py", "--sqlcipher-receipt",
                     str(self.root / "receipt.json"), "--prepare-only"]
        with patch.object(sys, "argv", arguments), \
                patch.object(product.resource, "setrlimit"), patch.object(product.signal, "signal"), \
                patch.object(product, "run_stage") as stage:
            with patch.object(prepare_sqlcipher, "load_receipt", side_effect=ValueError("bad receipt")), \
                    patch.object(product, "storage_environment") as environment:
                with self.assertRaisesRegex(ValueError, "bad receipt"):
                    product.main()
                environment.assert_not_called()
            with patch.object(prepare_sqlcipher, "load_receipt",
                              return_value=(self.root, {"native_library": "original"})), \
                    patch.object(product, "storage_environment",
                                 return_value=({"CARGO": "cargo"}, {"native_library": "changed"})):
                with self.assertRaisesRegex(RuntimeError, "product_storage_native_changed"):
                    product.main()
            stage.assert_not_called()


if __name__ == "__main__":
    unittest.main()
