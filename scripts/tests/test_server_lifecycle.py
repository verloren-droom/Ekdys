"""Control-pipe recovery and real server shutdown after network-owner failure."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import queue
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit
from urllib.request import build_opener, HTTPSHandler, ProxyHandler

from scripts import ROOT
from scripts.ekdys_tools import server_client, server_fixture
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir


SERVER = cargo_target_dir(os.environ) / "debug/ekdys-server"
WORKER = cargo_target_dir(os.environ) / "debug/ekdys-worker"
# stdin, stdout, stderr; four control/wakeup descriptors; listener; eight TCP
# owners. A further accept must fail before the user-space owner-limit check.
SERVER_FILE_DESCRIPTOR_LIMIT = 16


CONTROL_FIXTURE = r"""
import hashlib
import json
import os
from pathlib import Path
import sys

payload = json.loads(Path(sys.argv[4]).read_text())["payload"]
if sys.argv[1] != "--serve" or sys.argv[7] != hashlib.sha256(payload.encode("utf-8")).hexdigest():
    sys.exit(3)
mode_file = Path(sys.argv[2]).parent / "challenge-mode"
mode = mode_file.read_text() if mode_file.exists() else "normal"
challenge = {"administrator": "administrator:owner", "nonce": "f" * 64,
             "configurationHash": hashlib.sha256(payload.encode("utf-8")).hexdigest()}
if mode == "wrong-administrator":
    challenge["administrator"] = "administrator:other"
elif mode == "wrong-configuration":
    challenge["configurationHash"] = "0" * 64
elif mode == "upper-nonce":
    challenge["nonce"] = "F" * 64
elif mode == "extra-field":
    challenge["extra"] = True
encoded = json.dumps(challenge)
if mode == "duplicate-field":
    encoded = encoded[:-1] + ',"nonce":"' + "e" * 64 + '"}'
elif mode == "oversized":
    encoded += " " * 512
print("control_challenge " + encoded, flush=True)
if sys.stdin.readline() != "authenticate " + "d" * 128 + "\n":
    sys.exit(2)
print("control_authenticated extra" if mode == "wrong-acknowledgement" else "control_authenticated", flush=True)
for _ in range(4):
    sys.stdin.readline()
print("ready localhost:4444", flush=True)
next_status = "normal"
next_approval = "normal"
for command in sys.stdin:
    command = command.strip()
    if command.startswith("set-status "):
        next_status = command.removeprefix("set-status ")
        print("control_ok", flush=True)
    elif command.startswith("set-approval "):
        next_approval = command.removeprefix("set-approval ")
        print("control_ok", flush=True)
    elif command.startswith("approve "):
        mode, next_approval = next_approval, "normal"
        is_app = command == "approve app"
        package = Path(sys.argv[9 if is_app else 10])
        manifest = json.loads((package / "plugin.json").read_text())
        index = 0 if is_app else {"subscribe": 0, "read": 1, "invoke": 2}[command.split()[-1]]
        permission = manifest["permissions"][index]
        fields = {"id": manifest["name"], "capability": permission["capability"],
                  "scope": permission["scope"], "purpose": json.dumps(permission["purpose"], ensure_ascii=False),
                  "ttl": "900s", "choice": "[yes/deny]"}
        if mode in fields:
            fields[mode] = "wrong-request"
        prompt = "consent {id} {capability} {scope} {ttl} {purpose} {choice}".format(**fields)
        if mode == "extra":
            prompt += " extra"
        elif mode == "leading-space":
            prompt = " " + prompt
        elif mode == "trailing-nbsp":
            prompt += "\u00a0"
        if mode == "closed":
            break
        if mode in ("encoding", "incomplete", "line-limit"):
            os.write(1, {"encoding": b"\xff\n", "incomplete": b"partial consent",
                         "line-limit": b"x" * 4096}[mode])
            if mode == "incomplete":
                break
        else:
            print(prompt, flush=True)
        answer = sys.stdin.readline().strip()
        with (Path(sys.argv[2]).parent / "confirmations.jsonl").open("a") as record:
            record.write(json.dumps({"command": command, "answer": answer}) + "\n")
        if mode == "result":
            print("control_ok extra", flush=True)
        elif answer == "yes":
            print("control_ok", flush=True)
        else:
            print("control_rejected " + ("application" if is_app else "extension") + "_consent_denied", flush=True)
    elif command == "status":
        mode, next_status = next_status, "normal"
        application = {"id": "reference.application", "state": "enabled", "call_error": None}
        extension = {"id": "reference.extension", "state": "disabled", "call_error": "plugin_disabled"}
        status = {"authorization_locked": False, "application": application, "extension": extension,
                  "execution": {"count": 1, "max_us": 2, "total_us": 2}, "rejected": 0}
        if mode == "absent-extension":
            status["extension"] = None
        elif mode == "installed":
            application.update(state="installed", call_error="plugin_disabled")
            extension.update(state="enabled", call_error=None)
        elif mode == "missing-field":
            del status["extension"]
        elif mode == "missing-lock":
            del status["authorization_locked"]
        elif mode == "locked":
            status["authorization_locked"] = True
        elif mode == "lock-number":
            status["authorization_locked"] = 1
        elif mode == "lock-string":
            status["authorization_locked"] = "false"
        elif mode == "lock-null":
            status["authorization_locked"] = None
        elif mode == "extra-field":
            status["generation"] = 1
        elif mode == "application-null":
            status["application"] = None
        elif mode == "entry-extra-field":
            application["generation"] = 1
        elif mode == "entry-missing-field":
            del extension["call_error"]
        elif mode == "id-type":
            application["id"] = True
        elif mode == "id-empty":
            application["id"] = ""
        elif mode == "state":
            application["state"] = "running"
        elif mode == "error-type":
            application["call_error"] = []
        elif mode == "error-empty":
            application["call_error"] = ""
        elif mode == "extension-type":
            status["extension"] = []
        elif mode == "extension-invalid-entry":
            extension["state"] = False
        elif mode == "top-type":
            status = []
        elif mode == "json":
            print("{private malformed status", flush=True)
            continue
        elif mode == "duplicate-field":
            print('{"authorization_locked":false,"application":null,"application":' + json.dumps(application) +
                  ',"extension":' + json.dumps(extension) + '}', flush=True)
            continue
        elif mode == "closed":
            break
        elif mode in ("encoding", "incomplete", "line-limit"):
            os.write(1, {"encoding": b"\xff\n", "incomplete": b"private terminal fragment",
                         "line-limit": b"x" * 4096}[mode])
            if mode == "incomplete":
                break
            continue
        print(json.dumps(status), flush=True)
    elif command == "metrics":
        print(json.dumps({"accepted": 0}), flush=True)
    elif command == "reject":
        print("control_rejected permission_denied", flush=True)
    elif command == "quit":
        break
    else:
        print("control_ok", flush=True)
"""


@unittest.skipUnless(os.name == "posix", "control ownership requires POSIX process groups")
class ServerProcessControlTests(unittest.TestCase):
    """Synthetic management replies over actual pipes, without network listeners."""

    def setUp(self):
        # These fixtures isolate management framing and process ownership;
        # real checkpoint initialization is exercised by provisioning/TLS tests.
        checkpoint = patch.object(server_fixture, "initialize_credentials_checkpoint")
        checkpoint.start()
        self.addCleanup(checkpoint.stop)
        signer = patch.object(server_fixture, "_sign_bootstrap_payload", return_value={
            "publicKey": "a" * 64, "signature": "b" * 128,
        })
        signer.start()
        self.addCleanup(signer.stop)
        control = patch.object(server_fixture, "_sign_control_request", return_value={
            "publicKey": "c" * 64, "signature": "d" * 128,
        })
        self.control_sign = control.start()
        self.addCleanup(control.stop)

    @staticmethod
    def server_process_fixture(directory):
        server = directory / "control-server.py"
        server.write_text(f"#!{sys.executable}\n" + CONTROL_FIXTURE)
        server.chmod(0o700)
        return server

    def assert_server_closed(self, server_process, process):
        self.assertIsNotNone(process.poll())
        self.assertTrue(process.stdin.closed)
        self.assertTrue(process.stdout.closed)
        self.assertFalse(server_process.reader.is_alive())
        self.assertIsNone(server_process.process)

    def assert_normal_control(self, server_process):
        server_process.control("start app")
        self.assertEqual(server_process.metrics(), {"accepted": 0})
        self.assertEqual(server_process.status(), {
            "authorization_locked": False,
            "execution": {"count": 1, "max_us": 2, "total_us": 2},
            "rejected": 0,
            "application": {"id": "reference.application", "state": "enabled", "call_error": None},
            "extension": {"id": "reference.extension", "state": "disabled", "call_error": "plugin_disabled"},
        })

    def test_changed_control_challenge_never_receives_signature_then_new_child_recovers(self):
        create = subprocess.Popen
        processes = []

        def capture(*args, **kwargs):
            process = create(*args, **kwargs)
            processes.append(process)
            return process

        with tempfile.TemporaryDirectory(prefix="ekdys-control-challenge-test-") as temporary:
            directory = Path(temporary)
            server = self.server_process_fixture(directory)
            mode_file = directory / "challenge-mode"
            for mode in ("wrong-administrator", "wrong-configuration", "upper-nonce", "extra-field",
                         "duplicate-field", "oversized", "wrong-acknowledgement", "wrong-signer"):
                with self.subTest(mode=mode):
                    self.control_sign.reset_mock()
                    self.control_sign.side_effect = None
                    mode_file.write_text(mode)
                    if mode == "wrong-signer":
                        self.control_sign.side_effect = [
                            {"publicKey": "c" * 64, "signature": "d" * 128},
                            {"publicKey": "e" * 64, "signature": "d" * 128},
                        ]
                    expected = {
                        "wrong-acknowledgement": "server_control_authentication_failed",
                        "wrong-signer": "server_control_signer_mismatch",
                    }.get(mode, "server_control_challenge_invalid")
                    with patch.object(server_fixture.subprocess, "Popen", side_effect=capture):
                        with self.assertRaisesRegex(RuntimeError, "^" + expected + "$"):
                            server_fixture.ServerProcess(server, Path(sys.executable), directory)
                    self.assertEqual(self.control_sign.call_count,
                                     2 if mode in ("wrong-acknowledgement", "wrong-signer") else 1)
                    process = processes[-1]
                    self.assertIsNotNone(process.poll())
                    self.assertTrue(process.stdin.closed)
                    self.assertTrue(process.stdout.closed)
                    mode_file.unlink()
                    self.control_sign.side_effect = None
                    recovered = server_fixture.ServerProcess(server, Path(sys.executable), directory)
                    recovery_process = recovered.process
                    try:
                        self.assert_normal_control(recovered)
                        recovered.shutdown()
                    finally:
                        recovered.close()
                    self.assert_server_closed(recovered, recovery_process)

    def test_status_rejects_malformed_replies_then_control_metrics_and_status_recover(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-status-control-test-") as temporary:
            directory = Path(temporary)
            server = self.server_process_fixture(directory)
            server_process = server_fixture.ServerProcess(server, Path(sys.executable), directory)
            process = server_process.process
            try:
                self.assert_normal_control(server_process)
                server_process.control("set-status locked")
                self.assertTrue(server_process.status()["authorization_locked"])
                server_process.control("set-status absent-extension")
                self.assertIsNone(server_process.status()["extension"])
                server_process.control("set-status installed")
                installed = server_process.status()
                self.assertEqual(installed["application"]["state"], "installed")
                self.assertEqual(installed["application"]["call_error"], "plugin_disabled")
                self.assertEqual(installed["extension"]["state"], "enabled")
                self.assertIsNone(installed["extension"]["call_error"])
                for mode in ("json", "duplicate-field", "top-type", "missing-field", "missing-lock",
                             "lock-number", "lock-string", "lock-null", "extra-field", "application-null",
                             "entry-extra-field", "entry-missing-field", "id-type", "id-empty", "state",
                             "error-type", "error-empty", "extension-type", "extension-invalid-entry"):
                    with self.subTest(mode=mode):
                        server_process.control("set-status " + mode)
                        with self.assertRaisesRegex(RuntimeError, "^server_status_invalid$"):
                            server_process.status()
                        # One rejected response must not consume, suppress or
                        # reinterpret any later reply from the same open pipe.
                        self.assertIsNone(process.poll())
                        self.assert_normal_control(server_process)
                with self.assertRaisesRegex(RuntimeError, "^server_control_rejected$"):
                    server_process.control("reject")
                self.assert_normal_control(server_process)
                server_process.shutdown()
            finally:
                server_process.close()
            self.assertEqual(process.returncode, 0)
            self.assert_server_closed(server_process, process)

    def test_status_preserves_reader_failures_then_a_new_control_process_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-status-reader-test-") as temporary:
            directory = Path(temporary)
            server = self.server_process_fixture(directory)
            for mode, expected in (("closed", "server_control_closed"),
                                   ("encoding", "server_control_read_failed"),
                                   ("incomplete", "server_control_incomplete_line"),
                                   ("line-limit", "server_control_line_limit")):
                with self.subTest(mode=mode):
                    server_process = server_fixture.ServerProcess(server, Path(sys.executable), directory)
                    process = server_process.process
                    try:
                        self.assert_normal_control(server_process)
                        server_process.control("set-status " + mode)
                        with self.assertRaisesRegex(RuntimeError, "^" + expected + "$"):
                            server_process.status()
                    finally:
                        server_process.close()
                    self.assert_server_closed(server_process, process)
                    recovered = server_fixture.ServerProcess(server, Path(sys.executable), directory)
                    recovery_process = recovered.process
                    try:
                        self.assert_normal_control(recovered)
                        recovered.shutdown()
                    finally:
                        recovered.close()
                    self.assertEqual(recovery_process.returncode, 0)
                    self.assert_server_closed(recovered, recovery_process)

    def test_each_exact_permission_prompt_precedes_its_own_confirmation_and_control_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-approval-control-test-") as temporary:
            directory = Path(temporary)
            server = self.server_process_fixture(directory)
            server_process = server_fixture.ServerProcess(server, Path(sys.executable), directory)
            process = server_process.process
            expected = []
            try:
                self.assert_normal_control(server_process)
                for command in ("approve app", "approve extension subscribe", "approve extension read", "approve extension invoke"):
                    for allow in (False, True):
                        server_process.approve(command, allow=allow)
                        expected.append({"command": command, "answer": "yes" if allow else "deny"})
                        self.assert_normal_control(server_process)
                for command, allow in (("approve extension unknown", True), ("approve app\nyes", True),
                                       ("approve app", "yes")):
                    with self.assertRaisesRegex(RuntimeError, "^server_approval_command_invalid$"):
                        server_process.approve(command, allow=allow)
                    self.assert_normal_control(server_process)
                server_process.control("set-approval result")
                with self.assertRaisesRegex(RuntimeError, "^server_approval_result_invalid$"):
                    server_process.approve("approve app", allow=True)
                expected.append({"command": "approve app", "answer": "yes"})
                self.assert_normal_control(server_process)
                server_process.approve("approve app", allow=False)
                expected.append({"command": "approve app", "answer": "deny"})
                server_process.shutdown()
            finally:
                server_process.close()
            self.assertEqual([json.loads(line) for line in (directory / "confirmations.jsonl").read_text().splitlines()], expected)
            self.assertEqual(process.returncode, 0)
            self.assert_server_closed(server_process, process)

    def assert_prompt_rejected_then_owner_recovers(self, mode, code):
        with tempfile.TemporaryDirectory(prefix="ekdys-approval-prompt-test-") as temporary:
            directory = Path(temporary)
            server = self.server_process_fixture(directory)
            server_process = server_fixture.ServerProcess(server, Path(sys.executable), directory)
            process = server_process.process
            try:
                self.assert_normal_control(server_process)
                server_process.control("set-approval " + mode)
                with self.assertRaisesRegex(RuntimeError, "^" + code + "$"):
                    server_process.approve("approve extension read", allow=True)
            finally:
                server_process.close()
            self.assert_server_closed(server_process, process)
            self.assertFalse((directory / "confirmations.jsonl").exists(), "an invalid request must remain unapproved")
            recovered = server_fixture.ServerProcess(server, Path(sys.executable), directory)
            recovery_process = recovered.process
            try:
                recovered.approve("approve extension read", allow=True)
                self.assert_normal_control(recovered)
                recovered.shutdown()
            finally:
                recovered.close()
            self.assertEqual(recovery_process.returncode, 0)
            self.assert_server_closed(recovered, recovery_process)

    def test_changed_or_broken_prompts_never_receive_confirmation_then_a_new_owner_recovers(self):
        modes = [(field, "server_approval_prompt_invalid")
                 for field in ("id", "capability", "scope", "purpose", "ttl", "choice", "extra")]
        modes += [("closed", "server_control_closed"), ("encoding", "server_control_read_failed"),
                  ("incomplete", "server_control_incomplete_line"), ("line-limit", "server_control_line_limit")]
        for mode, code in modes:
            with self.subTest(mode=mode):
                self.assert_prompt_rejected_then_owner_recovers(mode, code)

    def test_prompt_whitespace_is_rejected_without_confirmation_then_new_owner_recovers(self):
        for mode in ("leading-space", "trailing-nbsp"):
            with self.subTest(mode=mode):
                self.assert_prompt_rejected_then_owner_recovers(mode, "server_approval_prompt_invalid")


class ServerProcessLifecycleTests(unittest.TestCase):
    def require_executables(self):
        for path in (SERVER, WORKER):
            self.assertTrue(path.is_file(), f"required executable is missing: {path}; run cargo build --workspace first")

    def assert_healthy(self, server_process, directory):
        metrics = server_process.metrics()
        self.assertIn("application_execution", metrics)
        self.assertEqual(metrics["accepted"], 0)
        context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        opener = build_opener(ProxyHandler({}), HTTPSHandler(context=context))
        with opener.open(server_process.origin + "/health", timeout=3) as response:
            self.assertEqual(response.status, 200)
            self.assertLessEqual(len(response.read(1025)), 1024)

    @staticmethod
    def start_lan(server, directory, address, material=None, *, packages=None):
        if material is None:
            credentials = directory / "credentials.json"
            material = server_fixture.create_credentials_file(credentials, server, packages=packages)
            _, trust, administrator = material
            server_fixture.initialize_credentials_checkpoint(
                server, credentials, directory / "checkpoint/current.json",
                trust, administrator.configuration_hash,
            )
        _, trust, administrator = material
        consents = ()
        if packages is None:
            packages = (server_fixture.REFERENCE_APPLICATION_PACKAGE, server_fixture.REFERENCE_EXTENSION_PACKAGE)
        else:
            consents = (server_fixture.ServerProcess._approval_prompt("approve app", allow=True, packages=packages),)
        config = server_fixture.write_lan_startup_config(
            directory, WORKER, packages, trust, administrator.configuration_hash, address,
        )
        return server_fixture.ServerProcess(
            server, WORKER, directory, bootstrap_credentials=material,
            startup_config=config, expected_address=address, packages=packages, startup_consents=consents,
        )

    def assert_process_group_gone(self, process):
        with self.assertRaises(ProcessLookupError, msg="server left a member of its owned process group alive"):
            os.killpg(process.pid, 0)

    def test_temporary_records_through_real_worker_and_independent_tls_sessions(self):
        self.require_executables()
        with tempfile.TemporaryDirectory(prefix="ekdys-drafts-") as temporary, ExitStack() as owners:
            directory = Path(temporary)
            address = server_fixture.default_lan_address()
            server_fixture.certificates(directory, address)
            plugin = directory / "drafts"
            plugin.mkdir()
            manifest = json.loads((server_fixture.REFERENCE_APPLICATION_PACKAGE / "plugin.json").read_text())
            manifest["name"] = "dev.ekdys.drafts"
            manifest["permissions"] = [
                {"capability": capability, "scope": "self", "purpose": "Synthetic drafts",
                 "required": capability == "host.app.handle"}
                for capability in ("host.app.handle", "host.record.read", "host.record.write")
            ]
            (plugin / "plugin.json").write_text(json.dumps(manifest), encoding="utf-8")
            (plugin / "plugin.js").write_text("""
                globalThis.handle = input => {
                    if (input.dataVersion === 1) {
                        const request = {dataVersion: 1, record: "draft"};
                        return input.request.value === "read"
                            ? {...request, operation: "read_temporary"}
                            : {...request, operation: "write_temporary", expected: null, value: input.request.value};
                    }
                    return {eventVersion: 1, state: null, events: [], view: {
                        text: "Draft", inputBinding: "view", items: [],
                        input: {id: "draft", label: "Draft", maxBytes: 512}
                    }};
                };
            """, encoding="utf-8")
            server = self.start_lan(SERVER, directory, address, packages=(plugin,))
            owners.callback(server.close)
            context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            sessions = []
            for token in server.credentials:
                cookie = server_client.login(server.origin, context, token)
                client = server_client.WebSocket(server.origin, context, cookie)
                owners.callback(client.close)
                sessions.append(client)
            alice, bob = sessions

            def request(client, request_id, value):
                client.send({"version": 1, "kind": "data", "id": request_id,
                             "revision": client.snapshot["revision"], "inputRevision": client.snapshot["inputRevision"],
                             "action": "draft", "value": value})
                result = client.read_json()
                self.assertEqual((result["kind"], result["id"]), ("data_result", request_id))
                return result

            server.approve("approve record write", allow=False)
            self.assertEqual(request(alice, 1, "first")["code"], "permission_denied")
            server.approve("approve record write", allow=True)
            self.assertEqual(request(alice, 2, "first")["revision"], "1")
            self.assertEqual(request(alice, 3, "read")["code"], "permission_denied")
            server.approve("approve record read", allow=True)
            self.assertIsNone(request(bob, 1, "read")["value"])
            self.assertEqual(request(bob, 2, "second")["revision"], "1")
            self.assertEqual(request(alice, 4, "read")["value"], "first")
            self.assertEqual(request(alice, 5, "replace")["code"], "storage_revision_conflict")
            server.control("revoke record read")
            self.assertEqual(request(bob, 3, "read")["code"], "permission_denied")
            server.approve("approve record read", allow=True)
            self.assertEqual(request(bob, 4, "read")["value"], "second")
            process = server.process
            for session in sessions:
                session.close()
            server.shutdown()
            self.assert_process_group_gone(process)

    def test_real_management_lock_keeps_tls_health_and_requires_separate_fresh_approvals(self):
        self.require_executables()
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-lock-test-") as temporary:
            directory = Path(temporary)
            address = server_fixture.default_lan_address()
            server_fixture.certificates(directory, address)
            server_process = self.start_lan(SERVER, directory, address)
            process = server_process.process
            try:
                self.assert_healthy(server_process, directory)
                self.assertFalse(server_process.status()["authorization_locked"])
                server_process.control("lock authorization")
                server_process.control("lock authorization")
                locked = server_process.status()
                self.assertTrue(locked["authorization_locked"])
                for entry in ("application", "extension"):
                    self.assertEqual(locked[entry]["state"], "disabled")
                    self.assertEqual(locked[entry]["call_error"], "authorization_locked")
                for command in ("start app", "start extension", "lock authorization extra"):
                    with self.assertRaisesRegex(RuntimeError, "^server_control_rejected$"):
                        server_process.control(command)
                # Confirmation cannot grant permission while the Host is locked.
                # The prompt succeeds; the actual Host decision remains refused.
                with self.assertRaisesRegex(RuntimeError, "^server_approval_rejected$"):
                    server_process.approve("approve app", allow=True)
                self.assert_healthy(server_process, directory)
                server_process.control("unlock authorization")
                self.assertFalse(server_process.status()["authorization_locked"])
                for command in ("start app", "start extension"):
                    with self.assertRaisesRegex(RuntimeError, "^server_control_rejected$"):
                        server_process.control(command)
                server_process.approve("approve app", allow=True)
                server_process.control("start app")
                status = server_process.status()
                self.assertIsNone(status["application"]["call_error"])
                self.assertEqual(status["extension"]["state"], "disabled")
                for capability in ("subscribe", "read", "invoke"):
                    with self.assertRaisesRegex(RuntimeError, "^server_control_rejected$"):
                        server_process.control("start extension")
                    server_process.approve("approve extension " + capability, allow=True)
                server_process.control("start extension")
                status = server_process.status()
                self.assertFalse(status["authorization_locked"])
                self.assertTrue(all(status[entry]["call_error"] is None
                                    for entry in ("application", "extension")))
                self.assert_healthy(server_process, directory)
                server_process.shutdown()
            finally:
                server_process.close()
            self.assertEqual(process.returncode, 0)
            self.assertFalse(server_process.reader.is_alive())
            self.assert_process_group_gone(process)

    def exercise_fatal_accept(self, partial_input, descriptor_limit=SERVER_FILE_DESCRIPTOR_LIMIT):
        self.require_executables()
        with tempfile.TemporaryDirectory(prefix="ekdys-lifecycle-test-") as temporary:
            directory = Path(temporary)
            address = server_fixture.default_lan_address()
            server_fixture.certificates(directory, address)
            diagnostic = directory / "server-error.txt"
            launcher = directory / "limited-server.py"
            # The limit applies only to this disposable child, before exec.
            # Stderr uses its existing descriptor, so capture adds no live FD.
            launcher.write_text(
                f"#!{sys.executable}\n"
                "import os, resource, sys\n"
                f"diagnostic = os.open({str(diagnostic)!r}, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)\n"
                "os.dup2(diagnostic, 2)\n"
                "os.close(diagnostic)\n"
                "_, hard_limit = resource.getrlimit(resource.RLIMIT_NOFILE)\n"
                f"resource.setrlimit(resource.RLIMIT_NOFILE, ({descriptor_limit}, hard_limit))\n"
                f"os.execv({str(SERVER)!r}, [{str(SERVER)!r}, *sys.argv[1:]])\n"
            )
            launcher.chmod(0o700)
            credentials = directory / "credentials.json"
            checkpoint = directory / "checkpoint/current.json"
            material = server_fixture.create_credentials_file(credentials, launcher)
            server_fixture.initialize_credentials_checkpoint(launcher, credentials, checkpoint, material[1],
                                                            material[2].configuration_hash)

            def policy_state():
                state = []
                for path in (credentials, checkpoint):
                    metadata = path.stat()
                    state.append((path.read_bytes(), metadata.st_ino, metadata.st_mtime_ns, metadata.st_mode))
                return state

            retained_policy = policy_state()
            server_process = self.start_lan(launcher, directory, address, material)
            process = server_process.process
            connections = []
            try:
                self.assert_healthy(server_process, directory)
                baseline_network = server_process.metrics()["network"]
                # The health connection must not consume this burst's fixed
                # accept window or leave an owner awaiting its next join pass.
                time.sleep(1.05)
                endpoint = urlsplit(server_process.origin)
                self.assertEqual(endpoint.hostname, str(address))
                self.assertIsNotNone(endpoint.port)
                target = (endpoint.hostname, endpoint.port)
                for _ in range(7):
                    connections.append(socket.create_connection(target, timeout=1))
                accepted_deadline = time.monotonic() + 1
                while True:
                    network = server_process.metrics()["network"]
                    for field in ("accept_rate_rejected", "connection_limit_rejected", "tls_failed"):
                        self.assertEqual(network[field], baseline_network[field], "setup connections were rejected before FD exhaustion")
                    if network["tcp_accepted"] == baseline_network["tcp_accepted"] + 7:
                        break
                    if time.monotonic() >= accepted_deadline:
                        self.fail("server did not accept the seven held TLS connections")
                    time.sleep(.01)
                if partial_input:
                    process.stdin.write(partial_input.encode("utf-8"))
                    process.stdin.flush()
                for _ in range(2):
                    try:
                        connections.append(socket.create_connection(target, timeout=1))
                    except OSError:
                        # Dropping the listener can reject a connect already
                        # racing with the fatal accept. The exit is checked below.
                        break
                self.assertGreaterEqual(len(connections), 8)
                failure_deadline = time.monotonic() + 3
                while "network_owner_failed" not in diagnostic.read_text():
                    if time.monotonic() >= failure_deadline:
                        self.fail("connection burst did not trigger the real accept failure")
                    time.sleep(.01)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    self.fail("server did not exit after its network owner failed while stdin stayed open")
                self.assertGreater(process.returncode, 0, "server must report failure through its normal exit path")
                self.assertFalse(process.stdin.closed, "the driver must keep stdin open until the server exits")
                self.assert_process_group_gone(process)
                server_process.reader.join(timeout=2)
                self.assertFalse(server_process.reader.is_alive(), "server stdout did not reach EOF")
                with self.assertRaisesRegex(RuntimeError, "^server_control_closed$"):
                    server_process.line(timeout=.1)
                with self.assertRaises(OSError):
                    with socket.create_connection(target, timeout=1):
                        self.fail("failed server kept accepting connections")
                for connection in connections:
                    connection.settimeout(1)
                    try:
                        self.assertEqual(connection.recv(1), b"", "retired TLS owner kept its socket open")
                    except ConnectionResetError:
                        pass
            finally:
                for connection in connections:
                    connection.close()
                # This cleanup happens after all exit assertions. It must not
                # supply quit/EOF or kill the group to make those assertions pass.
                server_process.close()
            self.assertTrue(process.stdin.closed)
            self.assertTrue(process.stdout.closed)
            self.assertIsNone(server_process.process)
            self.assertEqual(policy_state(), retained_policy)

            # Recovery reuses the same independently retained material and
            # initialized checkpoint instead of provisioning another identity.
            recovered = self.start_lan(SERVER, directory, address, material)
            recovered_process = recovered.process
            try:
                self.assert_healthy(recovered, directory)
                recovered.shutdown()
            finally:
                recovered.close()
            self.assertEqual(recovered_process.returncode, 0)
            self.assertFalse(recovered.reader.is_alive())
            self.assertEqual(policy_state(), retained_policy)

    def test_network_failure_exits_while_control_pipe_has_no_input(self):
        self.exercise_fatal_accept("")

    def test_network_failure_exits_while_control_pipe_has_an_incomplete_line(self):
        self.exercise_fatal_accept("met")

    def test_terminal_control_approves_reads_metrics_and_quits_with_master_open(self):
        self.require_executables()
        with tempfile.TemporaryDirectory(prefix="ekdys-terminal-test-") as temporary, ExitStack() as cleanup:
            directory = Path(temporary)
            address = server_fixture.default_lan_address()
            server_fixture.certificates(directory, address)
            credentials = directory / "credentials.json"
            _, trusted_key, administrator = server_fixture.create_credentials_file(credentials, SERVER)
            checkpoint = directory / "checkpoint/current.json"
            server_fixture.initialize_credentials_checkpoint(SERVER, credentials, checkpoint, trusted_key,
                                                            administrator.configuration_hash)
            config, digest = server_fixture.write_lan_startup_config(
                directory, WORKER, (server_fixture.REFERENCE_APPLICATION_PACKAGE,
                                    server_fixture.REFERENCE_EXTENSION_PACKAGE),
                trusted_key, administrator.configuration_hash, address,
            )
            master_descriptor, slave_descriptor = os.openpty()
            master = cleanup.enter_context(os.fdopen(master_descriptor, "wb", buffering=0))
            slave = cleanup.enter_context(os.fdopen(slave_descriptor, "rb", buffering=0))
            process = subprocess.Popen(
                [str(SERVER), "--serve-config", str(config), digest],
                cwd=ROOT, stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                start_new_session=True, env={**os.environ, "EKDYS_SERVER_PORT": "0"},
            )
            slave.close()
            cleanup.enter_context(process.stdout)
            cleanup.enter_context(process.stderr)
            output_reader = None

            def cleanup_server():
                try:
                    server_fixture.cleanup_process_group(process)
                finally:
                    if output_reader is not None and output_reader.reader.ident is not None:
                        output_reader.reader.join(timeout=2)
                        self.assertFalse(output_reader.reader.is_alive(), "terminal server reader did not stop")

            cleanup.callback(cleanup_server)
            # Reuse only ServerProcess's bounded stdout reader. This test owns the process
            # and PTY itself; Popen.stdin is None because its input is the slave.
            output_reader = server_fixture.ServerProcess.__new__(server_fixture.ServerProcess)
            output_reader.process = process
            output_reader.lines = queue.Queue(maxsize=128)
            output_reader.reader_lock = threading.Lock()
            output_reader.reader_error = None
            output_reader.reader = threading.Thread(target=output_reader.read_lines)
            output_reader.reader.start()
            challenge = output_reader.line(timeout=5)
            self.assertTrue(challenge.startswith("control_challenge "))
            request = challenge.removeprefix("control_challenge ")
            value = json.loads(request)
            self.assertEqual(set(value), {"administrator", "nonce", "configurationHash"})
            self.assertEqual(value["administrator"], "administrator:owner")
            self.assertEqual(value["configurationHash"], administrator.configuration_hash)
            proof = server_fixture._sign_control_request(SERVER, administrator.seed, request)
            self.assertEqual(proof["publicKey"], administrator.public_key)
            master.write(("authenticate " + proof["signature"] + "\n").encode("ascii"))
            self.assertEqual(output_reader.line(timeout=5), "control_authenticated")
            master.write(b"yes\n" * 4)
            for _ in range(8):
                if output_reader.line(timeout=30).startswith(f"ready {address}:"):
                    break
            else:
                self.fail("terminal server did not become ready")
            master.write(b"metrics\n")
            self.assertEqual(json.loads(output_reader.line())["accepted"], 0)
            master.write(b"quit\n")
            process.wait(timeout=5)
            self.assertEqual(process.returncode, 0)
            self.assertFalse(master.closed, "quit must finish without a terminal hangup")
            self.assert_process_group_gone(process)
            output_reader.reader.join(timeout=2)
            self.assertFalse(output_reader.reader.is_alive())


if __name__ == "__main__":
    unittest.main()
