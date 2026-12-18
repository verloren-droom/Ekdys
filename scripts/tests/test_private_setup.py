"""Native deployment entry, isolated archive, terminal handoff and diagnostics."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir
from scripts.ekdys_tools.server_fixture import OPENSSL_EC_REQUEST
from scripts.release.native_archives import NAMES, write_archive
from tests.support.terminal import Terminal


BIN = cargo_target_dir(os.environ) / "debug"
SERVER = BIN / "ekdys-server"


@unittest.skipUnless(os.name == "posix" and hasattr(os, "login_tty"), "Unix controlling terminal required")
class PrivateSetupTests(unittest.TestCase):
    def setUp(self):
        if not SERVER.is_file():
            self.skipTest("build workspace binaries before terminal integration tests")
        directory = tempfile.TemporaryDirectory(prefix="ekdys-server-config-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.log = self.root / "summary.json"

    def run_server(self, *args):
        return subprocess.run([SERVER, "setup", *args], capture_output=True, start_new_session=True,
                              cwd=self.root, timeout=10)

    def terminal(self, *args, program=SERVER):
        terminal = Terminal(program, ["setup", "--log", self.log, *args], cwd=self.root)
        self.addCleanup(terminal.close)
        return terminal

    def test_invalid_command_is_never_copied_and_headless_guide_does_not_create_a_log(self):
        result = self.run_server("--help")
        self.assertEqual(result.returncode, 0)
        self.assertIn(b"users init", result.stdout)
        for command in ([], ["bogus"], ["mail", "bogus"], ["users", "bogus", *["x"] * 5]):
            result = self.run_server("--log", self.log, *command)
            self.assertEqual(result.returncode, 1)
            self.assertNotIn(b"bogus", result.stderr + result.stdout)
            self.assertIn(b"usage:" if command else b"private_terminal_required", result.stderr)
            self.assertFalse(self.log.exists())

    def test_log_collisions_and_symlinks_reject_before_private_input(self):
        self.log.write_text("preserve")
        link = self.root / "link"
        link.symlink_to(self.log)
        for path in (self.log, link):
            result = self.run_server("--log", path, "admin", "init", self.root / "unused")
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"terminal_summary_create_failed", result.stderr)
            self.assertEqual(self.log.read_text(), "preserve")

    def test_cancel_before_handoff_creates_no_file(self):
        for answers in (["0"], ["2", "0"], ["3", "0"]):
            tty = self.terminal()
            tty.answer("请选择操作", answers[0])
            if len(answers) > 1:
                tty.answer("新建部署" if answers[0] == "2" else "管理员密文", answers[1])
            tty.finish()
            self.assertFalse(self.log.exists())

    def test_standalone_archive_creates_admin_and_reauthenticates_without_path_tools(self):
        archive = self.root / "server.tar.gz"
        entries = [dict(name=name, bytes=(BIN / name).stat().st_size, sha256=file_sha256(BIN / name))
                   for name in NAMES]
        write_archive(archive, BIN, entries, NAMES, json.dumps(dict(files=entries)).encode())
        extracted = self.root / "extracted"
        with tarfile.open(archive) as package:
            self.assertEqual(package.getnames(), [*NAMES, "release.json"])
            package.extractall(extracted, filter="data")
        deployment = self.root / "临时部署 $(unused)"
        with patch.dict(os.environ, {"PATH": str(extracted)}):
            tty = self.terminal(program=extracted / SERVER.name)
        tty.answer("请选择操作", "1")
        tty.answer("用于新建部署的目录", str(extracted))
        tty.answer("用于新建部署的目录", str(deployment))
        tty.answer("Type PRIVATE", "PRIVATE")
        self.assertEqual(json.loads(self.log.read_bytes()),
                         dict(version=1, operation="admin.init", status="running", exitCode=None))
        tty.answer("Type CREATE:", "CREATE")
        tty.until("administrator root and recovery seed. Type SAVED:")
        root = re.search(rb"Administrator root: ([a-f0-9]{64})", tty.data).group(1)
        os.write(tty.master, b"SAVED\n")
        tty.until("password and administrator recordHash. Type SAVED:")
        password = json.loads(re.search(rb'\{"version":1,.*\}', tty.data).group())["password"]
        os.write(tty.master, b"SAVED\n")
        tty.answer("Administrator root (", root.decode())
        tty.answer("Administrator password (", password)
        diagnostic = tty.finish()
        self.assertIn(b"Administrator sign-in verified", tty.data)
        self.assertNotIn(root, diagnostic)
        self.assertNotIn(password.encode(), diagnostic)
        self.assertEqual(self.log.stat().st_mode & 0o777, 0o600)
        self.assertEqual(json.loads(self.log.read_bytes()),
                         dict(version=1, operation="admin.init", status="succeeded", exitCode=0))
        record = deployment / "administrator/record.enc"
        self.assertEqual(record.stat().st_mode & 0o777, 0o600)
        self.assertNotIn(root, record.read_bytes())
        self.assertNotIn(password.encode(), record.read_bytes())
        self.assertFalse((deployment / "mail").exists())

    def test_mail_guide_uses_original_terminal_and_keeps_public_paths_out_of_summary(self):
        generated = subprocess.run([
            "openssl", "req", "-x509", *OPENSSL_EC_REQUEST, "-subj", "/CN=synthetic-mail.test", "-days", "1",
            "-keyout", "/dev/stdout", "-out", "/dev/stdout",
        ], capture_output=True, timeout=10, check=True).stdout
        roots = self.root / "public ca.pem"
        roots.write_bytes(generated[generated.index(b"-----BEGIN CERTIFICATE-----"):])
        deployment = self.root / "new deployment"
        tty = self.terminal()
        tty.answer("请选择操作", "2")
        tty.answer("用于新建部署的目录", str(deployment))
        tty.answer("公共 SMTP CA", str(roots))
        tty.answer("Type PRIVATE", "NO")
        self.assertIn(b"terminal_confirmation", tty.finish(False))
        self.assertFalse(deployment.exists())
        self.assertEqual(json.loads(self.log.read_bytes()),
                         dict(version=1, operation="mail.init", status="failed", exitCode=1))
        self.log = self.root / "test-summary.json"
        tty = self.terminal()
        tty.answer("请选择操作", "3")
        tty.answer("已有管理员密文", str(roots))
        tty.answer("独立保存的部署标识", "invalid")
        tty.answer("独立保存的部署标识", "a" * 64)
        tty.answer("当前管理员记录摘要", "b" * 64)
        tty.answer("已有邮件配置密文", str(roots))
        tty.answer("当前邮件配置摘要", "c" * 64)
        tty.answer("公共 SMTP CA", str(roots))
        tty.answer("Type PRIVATE", "NO")
        self.assertIn(b"terminal_confirmation", tty.finish(False))
        self.assertEqual(json.loads(self.log.read_bytes()),
                         dict(version=1, operation="mail.test", status="failed", exitCode=1))


class TestAvailabilityReport(unittest.TestCase):
    def test_declares_only_fixed_choices_and_preserves_existing_report(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "report.json"
            command = [sys.executable, "-m", "scripts.checks.availability", "--log", log,
                       "--authority", "none", "--mail", "configured", "--target", "linux-arm64",
                       "--second-endpoint", "yes"]
            result = subprocess.run(command, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0)
            original = log.read_bytes()
            self.assertEqual(json.loads(original), dict(
                version=1, operation="inputs.report", status="declared", availability=dict(
                    authority="none", mail="configured", target="linux-arm64", second_endpoint="yes")))
            self.assertEqual(log.stat().st_mode & 0o777, 0o600)
            self.assertEqual(subprocess.run(command, capture_output=True, timeout=10).returncode, 1)
            self.assertEqual(log.read_bytes(), original)
            result = subprocess.run([*command[:-1], "misplaced-secret"], capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 2)
            self.assertNotIn(b"misplaced-secret", result.stdout + result.stderr)
