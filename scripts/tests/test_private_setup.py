"""Summary safety and headless failure; no actual secrets or external services."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from scripts import ROOT
from tests.support.terminal import Terminal


SCRIPT = ("-m", "scripts.setup.private")


@unittest.skipUnless(os.name == "posix", "Unix launcher")
class PrivateSetupTests(unittest.TestCase):
    def guide_answer(self, terminal, answer, prompt="请输入选项数字："):
        terminal.until(prompt)
        os.write(terminal.master, answer.encode() + b"\n")

    def run_script(self, *arguments):
        return subprocess.run([sys.executable, *SCRIPT, *map(str, arguments)],
                              cwd=ROOT, capture_output=True, timeout=10)

    def test_help_invalid_input_and_log_collision_do_not_run_a_tool_or_copy_arguments(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = root / "summary.json"
            selected.write_text("preserve")
            result = self.run_script("--help")
            self.assertEqual(result.returncode, 0)
            self.assertIn(b"{inputs,mail,users,client}", result.stdout)
            result = self.run_script("--log", root / "unused.json", "guide")
            self.assertEqual(result.returncode, 2)
            self.assertIn(b"private_setup_arguments_invalid", result.stderr)
            self.assertFalse((root / "unused.json").exists())
            result = self.run_script("--password", "synthetic-misplaced-secret")
            self.assertEqual(result.returncode, 2)
            self.assertNotIn(b"synthetic-misplaced-secret", result.stderr)
            result = self.run_script("--server", "/bin/true", "--log", selected, "mail", "setup", "unused", "unused")
            self.assertEqual(result.returncode, 1)
            self.assertEqual(selected.read_text(), "preserve")
            target = root / "target"
            target.write_text("untouched")
            link = root / "link"
            link.symlink_to(target)
            result = self.run_script("--server", "/bin/true", "--log", link, "mail", "setup", "unused", "unused")
            self.assertEqual(result.returncode, 1)
            self.assertEqual(target.read_text(), "untouched")

    def test_summary_never_contains_paths_selections_or_program_output_and_preserves_exit_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tool = root / "trusted-fixture"
            tool.write_text("#!/bin/sh\nprintf 'synthetic-output-secret'\nprintf 'synthetic-error-secret' >&2\nexit 17\n")
            tool.chmod(0o700)
            selected = root / "summary.json"
            result = self.run_script("--server", tool, "--log", selected, "mail", "setup",
                                     "synthetic-sensitive-path", "synthetic-root-selection")
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(json.loads(selected.read_text()), dict(
                version=1, operation="mail.setup", status="failed", exitCode=17))
            self.assertEqual(selected.stat().st_mode & 0o777, 0o600)
            for sentinel in ("synthetic", str(root), str(tool)):
                self.assertNotIn(sentinel, selected.read_text())
            for operation in ("media-permission", "media-history"):
                policy_log = root / (operation + ".json")
                result = self.run_script("--server", tool, "--log", policy_log, "users", operation,
                                         *["synthetic-sensitive-selection"] * 5)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertEqual(json.loads(policy_log.read_text()), dict(
                    version=1, operation="users." + operation, status="failed", exitCode=17))
                for sentinel in ("synthetic", str(root), str(tool)):
                    self.assertNotIn(sentinel, policy_log.read_text())

    def test_availability_report_requires_allowlisted_choices_and_never_runs_private_tools(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = root / "availability.json"
            arguments = ("--server", root / "absent-server", "--cli", root / "absent-cli",
                         "--log", selected, "inputs", "--authority", "none", "--mail", "configured",
                         "--target", "linux-arm64", "--second-endpoint", "yes")
            result = self.run_script(*arguments)
            self.assertEqual(result.returncode, 0)
            self.assertEqual(json.loads(selected.read_text()), dict(
                version=1, operation="inputs.report", status="declared", availability=dict(
                    authority="none", mail="configured", target="linux-arm64", second_endpoint="yes")))
            self.assertEqual(selected.stat().st_mode & 0o777, 0o600)
            original = selected.read_bytes()
            self.assertEqual(self.run_script(*arguments).returncode, 1)
            self.assertEqual(selected.read_bytes(), original)
            invalid = root / "invalid.json"
            result = self.run_script("--log", invalid, "inputs", "--authority", "synthetic-misplaced-secret")
            self.assertEqual(result.returncode, 2)
            self.assertNotIn(b"synthetic-misplaced-secret", result.stdout + result.stderr)
            self.assertFalse(invalid.exists())

    def test_default_chinese_guide_reports_fixed_choices_displays_log_and_cancels_without_effects(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = root / "availability.json"
            terminal = Terminal(sys.executable, [*SCRIPT, "--log", selected,
                                                 "--server", root / "absent-server"])
            try:
                for choice in ("1", "1", "4", "1", "1"):
                    self.guide_answer(terminal, choice)
                diagnostic = terminal.finish()
                self.assertIn(str(selected).encode(), diagnostic)
                self.assertIn("环境声明已保存".encode(), diagnostic)
            finally:
                terminal.close()
            self.assertEqual(json.loads(selected.read_text()), dict(
                version=1, operation="inputs.report", status="declared", availability=dict(
                    authority="none", mail="not-configured", target="macos-arm64", second_endpoint="no")))
            cancelled = root / "cancelled.json"
            terminal = Terminal(sys.executable, [*SCRIPT, "--log", cancelled])
            try:
                self.guide_answer(terminal, "0")
                terminal.finish()
                self.assertIn("已取消".encode(), terminal.data)
            finally:
                terminal.close()
            self.assertFalse(cancelled.exists())
            partial = root / "partial.json"
            terminal = Terminal(sys.executable, [*SCRIPT, "--log", partial,
                                                 "--server", root / "absent-server"])
            try:
                for choice in ("1", "1", "4", "1", "2"):
                    self.guide_answer(terminal, choice)
                self.guide_answer(terminal, "0", "用于新建部署的目录")
                terminal.finish()
            finally:
                terminal.close()
            self.assertEqual(json.loads(partial.read_text())["status"], "declared")
            self.assertFalse((root / "partial-mail.json").exists())

    def test_guide_hands_public_paths_to_original_mail_entry_without_shell_and_log_contains_no_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            captured = root / "public-arguments.json"
            tool = root / "trusted-fixture"
            tool.write_text(f"#!{sys.executable}\nimport json,sys\nfrom pathlib import Path\n"
                            f"Path({str(captured)!r}).write_text(json.dumps(sys.argv[1:]))\n")
            tool.chmod(0o700)
            selected = root / "summary.json"
            deployment = root / "new deployment $(unused)"
            roots = root / "public ca.pem"
            roots.write_text("synthetic-public-certificate")
            terminal = Terminal(sys.executable, [*SCRIPT, "--server", tool, "--log", selected])
            try:
                for choice in ("1", "1", "4", "1", "2"):
                    self.guide_answer(terminal, choice)
                self.guide_answer(terminal, str(deployment), "用于新建部署的目录")
                self.guide_answer(terminal, str(roots), "公共SMTP CA证书PEM文件路径")
                diagnostic = terminal.finish()
                self.assertIn(str(selected).encode(), diagnostic)
                self.assertIn("SEND ONCE=确认".encode(), terminal.data)
            finally:
                terminal.close()
            self.assertEqual(json.loads(captured.read_text()), [
                "--mail-terminal", "setup", str(deployment), str(roots)])
            self.assertEqual(json.loads(selected.read_text())["status"], "declared")
            selected = root / "summary-mail.json"
            self.assertEqual(json.loads(selected.read_text()), dict(
                version=1, operation="mail.setup", status="succeeded", exitCode=0))
            self.assertNotIn(str(root), selected.read_text())
            self.assertFalse(deployment.exists())
            administrator = root / "administrator.enc"
            mail = root / "mail.enc"
            administrator.write_text("synthetic-ciphertext")
            mail.write_text("synthetic-ciphertext")
            tool.write_text(tool.read_text() + "sys.exit(17)\n")
            selected = root / "test-summary.json"
            terminal = Terminal(sys.executable, [*SCRIPT, "--server", tool, "--log", selected])
            try:
                for choice in ("1", "2", "4", "1", "2"):
                    self.guide_answer(terminal, choice)
                self.guide_answer(terminal, str(administrator), "已有管理员密文文件路径")
                self.guide_answer(terminal, "a" * 64, "独立保存的部署标识")
                self.guide_answer(terminal, "synthetic-misplaced-secret", "独立保存的当前管理员记录摘要")
                self.guide_answer(terminal, "b" * 64, "64位小写hex，0取消")
                self.guide_answer(terminal, str(mail), "已有邮件配置密文文件路径")
                self.guide_answer(terminal, "c" * 64, "独立保存的当前邮件配置摘要")
                self.guide_answer(terminal, str(roots), "公共SMTP CA证书PEM文件路径")
                terminal.finish(success=False)
            finally:
                terminal.close()
            self.assertEqual(json.loads(captured.read_text()), [
                "--mail-terminal", "test", str(administrator), "a" * 64, "b" * 64,
                str(mail), "c" * 64, str(roots)])
            self.assertEqual(json.loads(selected.read_text())["status"], "declared")
            selected = root / "test-summary-mail.json"
            self.assertEqual(json.loads(selected.read_text()), dict(
                version=1, operation="mail.test", status="failed", exitCode=17))
            self.assertNotIn("synthetic", selected.read_text())

    def test_headless_default_requires_foreground_terminal_and_does_not_create_log(self):
        with tempfile.TemporaryDirectory() as directory:
            selected = Path(directory) / "summary.json"
            result = subprocess.run([sys.executable, *SCRIPT, "--log", str(selected)],
                                    capture_output=True, start_new_session=True, timeout=10)
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"stage=public_guide", result.stderr)
            self.assertFalse(selected.exists())
