"""Real server/controlling-PTY journeys; all identities are disposable fixtures."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import termios
import unittest

from scripts.ekdys_tools.rust_toolchain import cargo_target_dir
from scripts.ekdys_tools.server_fixture import OPENSSL_EC_REQUEST
from tests.support.terminal import Terminal


SERVER = cargo_target_dir(os.environ) / "debug/ekdys-server"


@unittest.skipUnless(os.name == "posix" and hasattr(os, "login_tty"), "Unix controlling terminal required")
class MailTerminalTests(unittest.TestCase):
    def setUp(self):
        if not SERVER.is_file():
            self.skipTest("build the workspace server before terminal integration tests")
        self.directory = tempfile.TemporaryDirectory(prefix="ekdys-mail-terminal-")
        self.addCleanup(self.directory.cleanup)
        self.base = Path(self.directory.name)
        # Public synthetic certificate only; never persist a private test key.
        generated = subprocess.run([
            "openssl", "req", "-x509", *OPENSSL_EC_REQUEST, "-subj", "/CN=synthetic-mail.test", "-days", "1",
            "-keyout", "/dev/stdout", "-out", "/dev/stdout",
        ], capture_output=True, timeout=10, check=True).stdout
        self.roots = self.base / "roots.pem"
        self.roots.write_bytes(generated[generated.index(b"-----BEGIN CERTIFICATE-----"):])

    def terminal(self, *args):
        if getattr(self, "launcher", False):
            log = self.base / ("launcher-" + str(len(list(self.base.glob("launcher-*.json")))) + ".json")
            tty = Terminal(sys.executable, ["-m", "scripts.setup.private", "--server", SERVER,
                                           "--log", log, "mail", *args])
        else:
            tty = Terminal(SERVER, ["--mail-terminal", *args])
        self.addCleanup(tty.close)
        return tty

    def test_unified_launcher_keeps_secrets_with_original_terminal_and_encrypted_owners(self):
        self.launcher = True
        self.test_setup_authenticated_configuration_and_declined_send_then_wrong_login()
        reports = [json.loads(path.read_text()) for path in sorted(self.base.glob("launcher-*.json"))]
        self.assertEqual([r["status"] for r in reports], ["succeeded", "failed", "failed"])
        for report in reports:
            self.assertEqual(set(report), {"version", "operation", "status", "exitCode"})
        self.assertEqual(reports[0]["operation"], "mail.setup")

    def setup(self, oauth2=False):
        deployment = self.base / "deployment"
        tty = self.terminal("setup", deployment, self.roots)
        tty.answer("Type PRIVATE", "PRIVATE")
        tty.answer("Type CREATE:", "CREATE")
        data = tty.until("both roots and recovery seed. Type SAVED:")
        roots = dict((k.decode(), v.decode()) for k, v in re.findall(
            rb"(Deployment|Administrator root|Mail root|Recovery signing seed): ([a-f0-9]{64})", data))
        self.assertEqual(len(roots), 4)
        os.write(tty.master, b"SAVED\n")
        data = tty.until("password and administrator recordHash. Type SAVED:")
        delivery = json.loads(re.search(rb'\{"version":1,.*\}', data).group())
        os.write(tty.master, b"SAVED\n")
        tty.answer("Administrator root (", roots["Administrator root"])
        tty.answer("Administrator password (", delivery["password"])
        tty.answer("SMTP mode", "OAUTH2" if oauth2 else "LOGIN")
        tty.answer("SMTP certificate hostname", "smtp.example.test")
        tty.answer("Explicit public IPv4", "8.8.8.8")
        tty.answer("SMTP port:", "587" if oauth2 else "465")
        tty.answer("Administrator login mailbox", "synthetic-admin@example.test")
        tty.answer("SMTP sender/login mailbox", "")
        token = "synthetic-oauth-token-" + ("x" * 2500)
        if oauth2:
            tty.answer("Delegated SMTP.Send access token", token)
        else:
            tty.answer("SMTP client authorization code", "synthetic-authorization")
        tty.answer("DEFAULT", "DEFAULT")
        data = tty.until("exact candidate hash to publish:")
        mail_hash = re.search(rb"Mail candidate hash: ([a-f0-9]{64})", data).group(1).decode()
        os.write(tty.master, mail_hash.encode() + b"\n")
        tty.answer("Type TEST, or Enter to finish:", "")
        tty.finish()
        if oauth2:
            self.assertNotIn(token.encode(), tty.data)
            self.assertNotIn(token.encode(), (deployment / "mail/record.enc").read_bytes())
        return deployment, roots, delivery, mail_hash

    def test_setup_authenticated_configuration_and_declined_send_then_wrong_login(self):
        deployment, roots, admin, mail_hash = self.setup()
        for folder, size in [("administrator", 352), ("mail", 8288)]:
            path = deployment / folder / "record.enc"
            self.assertEqual(path.stat().st_size, size)
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(path.parent.stat().st_mode & 0o777, 0o700)
            self.assertEqual(set(path.parent.iterdir()), {path} if folder == "administrator" else {path, path.with_name("record.enc.sends.enc")})
            for secret in [*roots.values(), admin["password"], "synthetic-authorization", "synthetic-sender"]:
                self.assertNotIn(secret.encode(), path.read_bytes())
        args = [deployment / "administrator/record.enc", roots["Deployment"], admin["recordHash"],
                deployment / "mail/record.enc", mail_hash, self.roots]
        tty = self.terminal("test", *args)
        tty.answer("Type PRIVATE", "PRIVATE")
        tty.answer("Administrator root (", roots["Administrator root"])
        tty.answer("Administrator password (", admin["password"])
        tty.answer("Mail root for selected", roots["Mail root"])
        tty.answer("Test recipient mailbox", "synthetic-recipient@example.test")
        tty.answer("Type SEND ONCE:", "NO")
        self.assertIn(b"terminal_confirmation", tty.finish(False))
        tty = self.terminal("test", *args)
        tty.answer("Type PRIVATE", "PRIVATE")
        tty.answer("Administrator root (", roots["Administrator root"])
        tty.answer("Administrator password (", "0" * 64)
        self.assertIn(b"account_unauthorized", tty.finish(False))

    def test_oauth_access_token_is_saved_in_the_existing_envelope(self):
        self.launcher = True
        deployment, roots, admin, mail_hash = self.setup(oauth2=True)
        record = deployment / "mail/record.enc"
        self.assertEqual(record.stat().st_size, 8288)
        tty = self.terminal("test", deployment / "administrator/record.enc",
                            roots["Deployment"], admin["recordHash"],
                            record, mail_hash, self.roots)
        tty.answer("Type PRIVATE", "PRIVATE")
        tty.answer("Administrator root (", roots["Administrator root"])
        tty.answer("Administrator password (", admin["password"])
        tty.answer("Mail root for selected", roots["Mail root"])
        tty.answer("Test recipient mailbox", "synthetic-recipient@example.test")
        tty.answer("Type SEND ONCE:", "NO")
        self.assertIn(b"terminal_confirmation", tty.finish(False))

    def test_change_sender_preserves_budget_and_requires_candidate_confirmation(self):
        deployment, roots, admin, mail_hash = self.setup()
        record = deployment / "mail/record.enc"
        budget = record.with_name("record.enc.sends.enc")
        original = record.read_bytes()
        ledger = budget.read_bytes()

        def open_sender(expected):
            tty = self.terminal("sender", deployment / "administrator/record.enc",
                                roots["Deployment"], admin["recordHash"], record,
                                expected, self.roots)
            tty.answer("Type PRIVATE", "PRIVATE")
            tty.answer("Administrator root (", roots["Administrator root"])
            tty.answer("Administrator password (", admin["password"])
            tty.answer("Mail root (", roots["Mail root"])
            return tty

        for approve in (False, True):
            tty = open_sender(mail_hash)
            tty.until("Current SMTP sender: synthetic-admin@example.test")
            tty.answer("New SMTP sender/login mailbox", "new-sender@example.test")
            tty.answer("SMTP client authorization code", "replacement-authorization")
            data = tty.until("exact candidate hash to publish:")
            candidate = re.search(rb"Mail candidate hash: ([a-f0-9]{64})", data).group(1)
            os.write(tty.master, (candidate if approve else b"0" * 64) + b"\n")
            tty.finish(approve)
            self.assertEqual(budget.read_bytes(), ledger)
            if not approve:
                self.assertEqual(record.read_bytes(), original)
        self.assertNotIn(b"replacement-authorization", record.read_bytes())
        tty = open_sender(candidate.decode())
        tty.until("Current SMTP sender: new-sender@example.test")
        tty.answer("New SMTP sender/login mailbox", "")
        tty.finish()

    def test_active_mail_budget_cannot_be_reinitialized_through_private_launcher(self):
        self.launcher = True
        deployment, roots, admin, mail_hash = self.setup()
        budget = deployment / "mail/record.enc.sends.enc"
        saved = budget.read_bytes()
        args = [deployment / "administrator/record.enc", roots["Deployment"], admin["recordHash"],
                deployment / "mail/record.enc", mail_hash, self.roots]
        tty = self.terminal("finish-initialization", *args)
        tty.answer("Type PRIVATE", "PRIVATE")
        tty.answer("Administrator root (", roots["Administrator root"])
        tty.answer("Administrator password (", admin["password"])
        tty.answer("Mail root for interrupted", roots["Mail root"])
        tty.answer("Type FINISH:", "FINISH")
        self.assertIn(b"mail_configuration_invalid", tty.finish(False))
        self.assertEqual(budget.read_bytes(), saved)
        reports = [json.loads(path.read_text()) for path in sorted(self.base.glob("launcher-*.json"))]
        self.assertEqual(reports[-1], dict(version=1, operation="mail.finish-initialization", status="failed", exitCode=1))

    def test_cancel_overflow_backspace_queued_input_and_restore(self):
        for value, expected in [(b"\x03", b"terminal_cancelled"),
                                (b"P" * 8, b"terminal_input_invalid"),
                                (b"PRIVATE\nCREATE\n", b"terminal_cancelled")]:
            with self.subTest(value=value[:8]):
                path = self.base / ("not-created-" + str(len(value)))
                tty = self.terminal("setup", path, self.roots)
                tty.until("Type PRIVATE")
                os.write(tty.master, value)
                if value.startswith(b"PRIVATE"):
                    tty.until("Type CREATE:")
                    os.write(tty.master, b"\x03")
                self.assertIn(expected, tty.finish(False))
                self.assertFalse(path.exists())
        tty = self.terminal("setup", self.base / "backspace", self.roots)
        tty.answer("Type PRIVATE", "PRIVATX\x7fE")
        tty.until("Type CREATE:")
        os.write(tty.master, b"\x04")
        self.assertIn(b"terminal_cancelled", tty.finish(False))
        tty = self.terminal("setup", self.base / "mode-changed", self.roots)
        tty.until("Type PRIVATE")
        changed = termios.tcgetattr(tty.slave)
        changed[3] |= termios.ECHO
        termios.tcsetattr(tty.slave, termios.TCSANOW, changed)
        os.write(tty.master, b"X")
        self.assertIn(b"terminal_mode_changed", tty.finish(False))

    @unittest.skipUnless(sys.platform == "darwin", "macOS terminal pending input")
    def test_macos_pending_input_is_discarded_before_entering_private_mode(self):
        path = self.base / "pending-input"
        tty = Terminal(SERVER, ["--mail-terminal", "setup", path, self.roots], pending_input=True)
        self.addCleanup(tty.close)
        tty.answer("Type PRIVATE", "PRIVATE")
        tty.until("Type CREATE:")
        os.write(tty.master, b"\x03")
        self.assertIn(b"terminal_cancelled", tty.finish(False))
        self.assertFalse(path.exists())

    def test_user_directory_terminal_confirms_creation_and_declines_registration_without_sending(self):
        deployment, roots, admin, mail_hash = self.setup()
        users = deployment / "users"
        users.mkdir(mode=0o700)
        record = users / "record.enc"
        common = [deployment / "administrator/record.enc", roots["Deployment"], admin["recordHash"], record]
        def start(action, *extra):
            tty = Terminal(SERVER, ["--users-terminal", action, *map(str, common), *map(str, extra)])
            self.addCleanup(tty.close)
            tty.answer("Type PRIVATE:", "PRIVATE")
            tty.answer("Administrator root (", roots["Administrator root"])
            tty.answer("Administrator password (", admin["password"])
            tty.answer("User directory root (", "07" * 32)
            return tty
        tty = start("initialize")
        tty.answer("exact candidate hash to publish:", "0" * 64)
        self.assertIn(b"user_directory_confirmation", tty.finish(False))
        self.assertFalse(record.exists())
        tty = start("initialize")
        data = tty.until("exact candidate hash to publish:")
        selected = re.search(rb"User directory candidate hash: ([a-f0-9]{64})", data).group(1).decode()
        os.write(tty.master, selected.encode() + b"\n")
        tty.finish()
        self.assertIn(f"users_initialized {selected} 0".encode(), tty.data)
        original = record.read_bytes()
        budget = record.with_name(record.name + ".attempts.enc")
        self.assertEqual(budget.stat().st_mode & 0o777, 0o600)
        self.assertEqual(len(budget.read_bytes()), 1120)
        budget.unlink()  # Synthetic interrupted initialization only; no accounts yet.
        tty = start("finish-initialization", selected)
        tty.answer("Type FINISH:", "NO")
        self.assertIn(b"account_terminal_confirmation", tty.finish(False))
        self.assertFalse(budget.exists())
        tty = start("finish-initialization", selected)
        tty.answer("Type FINISH:", "FINISH")
        tty.finish()
        self.assertIn(f"users_initialization_finished {selected} 0".encode(), tty.data)
        self.assertEqual(record.read_bytes(), original)
        self.assertEqual(len(budget.read_bytes()), 1120)
        self.assertEqual(record.stat().st_mode & 0o777, 0o600)
        tty = start("register", selected, deployment / "mail/record.enc", mail_hash, self.roots)
        tty.answer("Mail root for the selected", roots["Mail root"])
        tty.answer("Register mailbox (", "synthetic-recipient@example.test")
        tty.answer("Type SEND ONCE:", "NO")
        self.assertIn(b"terminal_confirmation", tty.finish(False))
        self.assertEqual(record.read_bytes(), original)
        self.assertEqual(set(users.iterdir()), {record, record.with_name(record.name + ".attempts.enc")})
        for value in [admin["password"], roots["Administrator root"], roots["Mail root"], "synthetic-recipient"]:
            self.assertNotIn(value.encode(), original)

    def test_no_controlling_terminal_and_invalid_public_arguments(self):
        for args, expected in [(["setup", self.base / "unused", self.roots], b"private_terminal_required"),
                               (["unknown"], b"usage:"),
                               (["test", "bad"], b"usage:")]:
            result = subprocess.run([SERVER, "--mail-terminal", *map(str, args)],
                                    stdin=subprocess.DEVNULL, capture_output=True,
                                    start_new_session=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
            self.assertIn(expected, result.stderr)

    def test_mail_limits_show_and_confirmed_change_use_encrypted_configuration_and_keep_ledger(self):
        self.launcher = True
        deployment, roots, admin, mail_hash = self.setup()
        record = deployment / "mail/record.enc"
        budget = record.with_name("record.enc.sends.enc")
        saved = budget.read_bytes()
        common = [deployment / "administrator/record.enc", roots["Deployment"], admin["recordHash"], record]
        def start(selected):
            tty = self.terminal("limits", *common, selected, self.roots)
            tty.answer("Type PRIVATE", "PRIVATE")
            tty.answer("Administrator root (", roots["Administrator root"])
            tty.answer("Administrator password (", admin["password"])
            tty.answer("Mail root (", roots["Mail root"])
            return tty
        tty = start(mail_hash)
        tty.answer("SHOW", "CHANGE")
        tty.answer("CUSTOM", "CUSTOM")
        for prompt, value in [("每发送窗口次数", "2"), ("发送窗口秒数", "120"),
                              ("单邮箱发送冷却秒数", "180"), ("每验证窗口次数", "10"),
                              ("验证窗口秒数", "120"), ("单邮箱300秒内验证次数", "3"),
                              ("验证码有效秒数", "120"), ("每挑战尝试次数", "3")]:
            tty.answer(prompt, value)
        data = tty.until("exact candidate hash to publish:")
        selected = re.search(rb"Mail candidate hash: ([a-f0-9]{64})", data).group(1).decode()
        os.write(tty.master, selected.encode() + b"\n")
        tty.finish()
        self.assertNotEqual(selected, mail_hash)
        self.assertEqual(budget.read_bytes(), saved)
        tty = start(selected)
        tty.answer("SHOW", "SHOW")
        tty.finish()
        self.assertIn("发送 2 次 / 120 秒".encode(), tty.data)
        for report in self.base.glob("launcher-*.json"):
            data = json.loads(report.read_text())
            self.assertEqual(set(data), {"version", "operation", "status", "exitCode"})
            self.assertEqual(data["status"], "succeeded")
        for value in ("synthetic-authorization", "synthetic-sender", *roots.values()):
            self.assertNotIn(value.encode(), record.read_bytes() + budget.read_bytes())
