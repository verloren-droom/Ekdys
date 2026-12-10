"""Durable authorization through real encrypted files, CLI, TLS and WSS."""
from contextlib import ExitStack
from dataclasses import dataclass, replace
import hashlib
import os
from pathlib import Path
import secrets
import select
import ssl
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

from scripts.ekdys_tools import server_client
from scripts.tests import provider_exchange
from scripts.tests import test_sealed_authorization as sealed
from scripts.tests import test_subjects as subjects


server_fixture = subjects.server_fixture
ROOT, SERVER, WORKER = subjects.ROOT, subjects.SERVER, subjects.WORKER


@dataclass(frozen=True)
class _RetainedDecision:
    """Synthetic external controller material, retained before acknowledging."""
    previous_hash: str
    proposed_hash: str
    revision: int
    ciphertext: str


def _prepared_decision(line, previous_hash):
    """Validate the bounded receipt independently of the Rust state decoder."""
    if not isinstance(line, str) or not line.isascii() or len(line.encode("ascii")) > 4096:
        raise RuntimeError("authorization_receipt_invalid")
    fields = line.split(" ")
    if len(fields) != 5 or fields[0] != "authorization_state_prepared":
        raise RuntimeError("authorization_receipt_invalid")
    old_hash, new_hash, revision, ciphertext = fields[1:]
    if (old_hash != previous_hash or not server_fixture._lower_hex(new_hash, 64)
            or not server_fixture._lower_hex(ciphertext, 2144)
            or hashlib.sha256(ciphertext.encode("ascii")).hexdigest() != new_hash
            or new_hash == old_hash or not revision.isdecimal() or int(revision) <= 1):
        raise RuntimeError("authorization_receipt_invalid")
    return _RetainedDecision(old_hash, new_hash, int(revision), ciphertext)


class _DurableServerProcess(sealed._SealedServerProcess):
    """Synthetic independent controller; never reuse saved Allow as consent."""
    def __init__(self, *arguments, **options):
        self.state_path, self.state_hash = options["authorization_state"]
        self.retained_decisions = []
        self._approval_exchange = False
        super().__init__(*arguments, **options)

    def retain(self, decision):
        if decision.previous_hash != self.state_hash:
            raise RuntimeError("authorization_receipt_stale")
        # This fixture retains synthetic material in memory. Product custody
        # must make the candidate and prospective pin durable before its ACK.
        self.retained_decisions.append(decision)
        self.state_hash = decision.proposed_hash

    def approve(self, command, *, allow):
        self._approval_exchange = True
        try:
            super().approve(command, allow=allow)
        finally:
            self._approval_exchange = False

    def prepare_approval(self, command, *, allow):
        """Stop at the real receipt so a journey can exercise a lost ACK."""
        if self._request(command) != self._approval_prompt(command, allow=allow):
            raise RuntimeError("server_approval_prompt_invalid")
        return _prepared_decision(self._request("yes" if allow else "deny"), self.state_hash)

    def _request(self, command):
        response = super()._request(command)
        if self._approval_exchange and response.startswith("authorization_state_prepared "):
            decision = _prepared_decision(response, self.state_hash)
            self.retain(decision)
            response = super()._request("commit authorization " + decision.proposed_hash)
            if self.state_path.read_bytes() != decision.ciphertext.encode("ascii"):
                raise RuntimeError("authorization_commit_not_persisted")
        return response


class _AuthorizationStateFixture(unittest.TestCase):
    """Shared durable-state setup without independently discovered journeys."""
    create_configuration = subjects.SubjectFlowTests.create_configuration
    write_configuration = staticmethod(subjects.SubjectFlowTests.write_configuration)
    write_checkpoint = staticmethod(subjects.SubjectFlowTests.write_checkpoint)
    assert_stopped = subjects.SubjectFlowTests.assert_stopped
    assert_cookie_rejected = subjects.SubjectFlowTests.assert_cookie_rejected
    send_and_observe = subjects.SubjectFlowTests.send_and_observe
    publish_configuration = subjects.SubjectFlowTests.publish_configuration
    command = sealed.SealedAuthorizationFlowTests.command
    file_state = staticmethod(sealed.SealedAuthorizationFlowTests.file_state)

    @staticmethod
    def tls_context(directory):
        context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        return context

    def open_subject(self, owners, server, context, token):
        cookie = server_client.login(server.origin, context, token)
        websocket = server_client.WebSocket(server.origin, context, cookie)
        owners.callback(websocket.close)
        return cookie, websocket

    @staticmethod
    def archive_directory(directory):
        path = directory / "archive"
        path.mkdir(mode=0o700)
        return path

    def prepare_rotation(self, directory, configuration, path, state_hash, archive, key, *, error=None):
        protected = (path, directory / "credentials.json", directory / "checkpoint/current.json")
        before = tuple(self.file_state(item) for item in protected)
        output = self.command(self.state_command(
            directory, configuration, "--prepare-authorization-rotation", path, state_hash, str(archive),
        ), key, error=error)
        self.assertEqual(tuple(self.file_state(item) for item in protected), before)
        if error is not None:
            self.assertEqual(output, b"")
            return None
        self.assertTrue(output.endswith(b"\n"))
        self.assertEqual(output.count(b"\n"), 1)
        decision = _prepared_decision(output[:-1].decode("ascii"), state_hash)
        self.assertEqual(archive.read_bytes(), before[0][0])
        self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
        self.assertEqual(archive.stat().st_nlink, 1)
        self.assertEqual(len(archive.read_bytes()), 2144)
        return decision

    def commit_rotation(self, directory, configuration, path, archive, key, decision, *, error=None):
        before = tuple(self.file_state(item) for item in (
            directory / "credentials.json", directory / "checkpoint/current.json",
        ))
        output = self.command(self.state_command(
            directory, configuration, "--commit-authorization-rotation", path,
            decision.previous_hash, decision.proposed_hash, str(archive),
        ), key + decision.ciphertext.encode("ascii"), error=error)
        self.assertEqual(tuple(self.file_state(item) for item in (
            directory / "credentials.json", directory / "checkpoint/current.json",
        )), before)
        if error is None:
            self.assertEqual(output, (f"authorization_state_rotated {decision.revision} "
                                      f"{decision.proposed_hash}\n").encode("ascii"))
            self.assertEqual(path.read_bytes(), decision.ciphertext.encode("ascii"))
        else:
            self.assertEqual(output, b"")

    def fill_history(self, server, path, *, locked=False):
        # The first two choices are unlock and fresh application approval.
        # Distinct explicit confirmations consume entries even for the same
        # permission. The final event records an actual revoke or Host lock.
        for count in range(3, 256):
            server.approve("approve extension read", allow=True)
            self.assertEqual(server.retained_decisions[-1].revision, count + 1)
        final = self.prepare(server, "lock authorization" if locked else "revoke read", server.state_hash)
        self.commit(server, final, path)
        self.assertEqual(final.revision, 257)
        self.assertEqual(len(server.retained_decisions), 256)
        self.assert_audit(server, 256, 1, "0" * 64)

    def assert_audit(self, server, count, base_revision, segment_hash):
        self.assertEqual(server._request("audit authorization"),
                         f"authorization_audit {base_revision + count} {count} 256 "
                         f"{server.state_hash} {base_revision} {segment_hash}")

    def broken_output(self, arguments, request, error):
        arguments = provider_exchange.arguments(arguments)
        protected = "--startup-provider" in arguments
        read_descriptor, write_descriptor = os.pipe()
        try:
            if not protected:
                os.close(read_descriptor)
                read_descriptor = None
            with os.fdopen(write_descriptor, "wb", buffering=0) as output, tempfile.TemporaryFile() as diagnostic:
                write_descriptor = None

                def exchange(child):
                    nonlocal read_descriptor
                    if not protected:
                        child.communicate(input=request, timeout=5)
                        return
                    deadline = time.monotonic() + 5
                    captured = bytearray()
                    while True:
                        remaining = deadline - time.monotonic()
                        if remaining <= 0 or not select.select([read_descriptor], [], [], remaining)[0]:
                            raise subprocess.TimeoutExpired(child.args, 5)
                        block = os.read(read_descriptor, 4097 - len(captured))
                        if not block:
                            raise RuntimeError("provider_fixture_challenge_closed")
                        captured.extend(block)
                        if len(captured) > 4096:
                            raise RuntimeError("provider_fixture_output_limit")
                        nonce = provider_exchange.captured_challenge(captured)
                        if nonce is not None:
                            break
                    self.last_broken_stdout = bytes(captured)
                    # The public challenge was flushed successfully. Only the
                    # final operation receipt loses its reader; this must still
                    # exercise committed/unknown, not an earlier prompt failure.
                    os.close(read_descriptor)
                    read_descriptor = None
                    response = provider_exchange.bind(request, nonce)
                    try:
                        remaining = deadline - time.monotonic()
                        if remaining <= 0:
                            raise subprocess.TimeoutExpired(child.args, 5)
                        child.communicate(input=response, timeout=remaining)
                    finally:
                        response[:] = bytes(len(response))

                _, code, outlived = subjects.run_process_group(
                    [str(SERVER), *arguments], exchange,
                    cwd=ROOT, stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
                )
                diagnostic.seek(0)
                self.assertEqual((code, outlived, diagnostic.read(1025)),
                                 (1, False, (error + "\n").encode("ascii")))
        finally:
            if read_descriptor is not None:
                os.close(read_descriptor)
            if write_descriptor is not None:
                os.close(write_descriptor)

    def fixture(self, directory):
        for executable in (SERVER, WORKER):
            self.assertTrue(executable.is_file(), "build current workspace before this real durable-state journey")
        key, root_seed = secrets.token_bytes(32), secrets.token_bytes(32)
        entries = [("subject:alice", secrets.token_hex(32)), ("subject:bob", secrets.token_hex(32))]
        state_id = secrets.token_hex(16)
        configuration = self.create_configuration(entries, root_seed, authorization_state=state_id)
        server_fixture.certificates(directory)
        self.write_configuration(directory / "credentials.json", configuration)
        self.write_checkpoint(directory, configuration)
        state_directory = directory / "authorization"
        state_directory.mkdir(mode=0o700)
        path = state_directory / "state.enc"
        output = self.command(self.state_command(directory, configuration, "--initialize-authorization-state", path), key)
        prefix = b"authorization_state_initialized "
        self.assertTrue(output.startswith(prefix))
        self.assertTrue(output.endswith(b"\n"))
        state_hash = output[len(prefix):-1].decode("ascii")
        self.assertTrue(server_fixture._lower_hex(state_hash, 64))
        self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), state_hash)
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertEqual(path.stat().st_nlink, 1)
        self.assertEqual(sorted(item.name for item in state_directory.iterdir()), [path.name])
        self.assertNotIn(key, path.read_bytes())
        self.assertNotIn(b"subject:", path.read_bytes())
        return configuration, key, root_seed, state_id, path, state_hash

    @staticmethod
    def state_command(directory, configuration, mode, path, *hashes):
        return [mode, str(directory / "credentials.json"), str(directory / "checkpoint/current.json"),
                configuration.trusted_key, configuration.administrator.configuration_hash, str(path), *hashes]

    @staticmethod
    def startup_arguments(directory, configuration, path, state_hash, *, check=False, include_state=True):
        arguments = ["--check-config" if check else "--serve"]
        if include_state:
            arguments.extend(["--authorization-state", str(path), state_hash])
        arguments.extend([str(directory / "server.pem"), str(directory / "server.key"),
                          str(directory / "credentials.json"), str(directory / "checkpoint/current.json"),
                          configuration.trusted_key, configuration.administrator.configuration_hash])
        if not check:
            arguments.extend([str(WORKER), str(server_fixture.REFERENCE_APPLICATION_PACKAGE),
                              str(server_fixture.REFERENCE_EXTENSION_PACKAGE)])
        return arguments

    def start_server(self, directory, configuration, key, path, state_hash, *, diagnostic=None):
        administrator = replace(configuration.administrator, startup_approvals=0)
        create = subprocess.Popen

        def capture(arguments, *positional, **options):
            if diagnostic is not None and arguments[:2] == [str(SERVER.resolve()), "--serve"]:
                options["stderr"] = diagnostic
            return create(arguments, *positional, **options)

        with patch.object(server_fixture.subprocess, "Popen", side_effect=capture):
            server = _DurableServerProcess(
                SERVER, WORKER, directory, authorization_key=key, authorization_state=(path, state_hash),
                bootstrap_credentials=(configuration.tokens, configuration.trusted_key, administrator),
            )
        self.addCleanup(server.close)
        return server

    def prepare(self, server, command, previous_hash):
        line = server._request(command)
        return _prepared_decision(line, previous_hash)

    def commit(self, server, decision, path, *, response="control_ok"):
        server.retain(decision)
        self.assertEqual(server._request("commit authorization " + decision.proposed_hash), response)
        self.assertEqual(path.read_text(), decision.ciphertext)
        self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), decision.proposed_hash)
        return decision.proposed_hash

    def unlock(self, server, state_hash, path):
        decision = self.prepare(server, "unlock authorization", state_hash)
        state_hash = self.commit(server, decision, path)
        self.assertFalse(server.status()["authorization_locked"])
        self.assertEqual(server._request("start app"), "control_rejected permission_denied")
        return state_hash

    def approve_and_start(self, server):
        server.approve("approve app", allow=True)
        self.assertEqual(server._request("start app"), "control_ok")
        self.assertIsNone(server.status()["application"]["call_error"])

    def assert_locked(self, server, *, application_state="installed", extension_state="installed"):
        status = server.status()
        self.assertTrue(status["authorization_locked"])
        for name, expected_state in (("application", application_state), ("extension", extension_state)):
            self.assertEqual(status[name]["state"], expected_state)
            self.assertEqual(status[name]["call_error"], "authorization_locked")
        self.assertEqual(server._request("start app"), "control_rejected authorization_locked")

    def recover(self, directory, configuration, path, key, decision, *, error=None):
        result = self.command(self.state_command(
            directory, configuration, "--recover-authorization-state", path,
            decision.previous_hash, decision.proposed_hash,
        ), key + decision.ciphertext.encode("ascii"), error=error)
        expected = ("authorization_state_recovered " + decision.proposed_hash + "\n").encode("ascii")
        self.assertEqual(result, expected if error is None else b"")


@unittest.skipUnless(os.name == "posix", "durable control requires POSIX private files and pipes")
class AuthorizationStateFlowTests(_AuthorizationStateFixture):
    def test_real_lock_survives_restart_and_unlock_requires_new_consent_before_wss_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-durable-authorization-") as temporary, ExitStack() as connections:
            directory = Path(temporary)
            configuration, key, root_seed, state_id, path, state_hash = self.fixture(directory)
            context = self.tls_context(directory)
            server = self.start_server(directory, configuration, key, path, state_hash)
            process = server.process
            try:
                self.assert_locked(server)
                self.assertEqual(server.metrics()["application_execution"]["count"], 0)
                state_hash = self.unlock(server, state_hash, path)
                self.approve_and_start(server)
                state_hash = server.state_hash
                # The durable state key is independent of whether administrator
                # policy is public metadata or sealed. A public→public signed
                # restriction still applies while this service owns its lease.
                authorization = server_fixture.reference_authorization()
                authorization[1]["capabilities"].remove("host.event.read")
                restricted = self.create_configuration(
                    list(zip(("subject:alice", "subject:bob"), configuration.tokens)), root_seed,
                    administrator=configuration.administrator, authorization=authorization,
                    authorization_state=state_id,
                )
                state_before_policy = self.file_state(path)
                application_before_policy = server.status()["application"]
                self.publish_configuration(directory, configuration, restricted)
                server.control("apply authorization " + restricted.administrator.configuration_hash)
                self.assertEqual(server.status()["application"], application_before_policy)
                self.assertEqual(server.status()["extension"]["call_error"], "policy_denied")
                self.assertEqual(server._request("start extension"), "control_rejected policy_denied")
                self.assertEqual(self.file_state(path), state_before_policy)
                configuration = restricted
                published_configuration = self.file_state(directory / "credentials.json")
                published_checkpoint = self.file_state(directory / "checkpoint/current.json")
                left_cookie = server_client.login(server.origin, context, configuration.tokens[0])
                right_cookie = server_client.login(server.origin, context, configuration.tokens[1])
                left = server_client.WebSocket(server.origin, context, left_cookie)
                connections.callback(left.close)
                right = server_client.WebSocket(server.origin, context, right_cookie)
                connections.callback(right.close)
                self.send_and_observe(left, right, "subject:alice", "synthetic before durable lock", 0)
                decision = self.prepare(server, "lock authorization", state_hash)
                state_hash = self.commit(server, decision, path)
                self.assert_locked(server, application_state="disabled", extension_state="disabled")
                self.assertEqual(left.read_json(), {"version": 1, "kind": "unavailable", "code": "authorization_locked"})
                self.assertEqual(right.read_json(), {"version": 1, "kind": "unavailable", "code": "authorization_locked"})
                left.send({"version": 1, "kind": "input", "id": 2,
                           "revision": left.snapshot["revision"], "inputRevision": left.snapshot["inputRevision"],
                           "action": "send", "value": "synthetic stale input after lock"})
                refusal = left.read_json()
                self.assertEqual((refusal["kind"], refusal["status"], refusal["code"]),
                                 ("result", "rejected", "authorization_locked"))
                self.assertEqual(server.metrics()["accepted"], 1)
                left.close()
                right.close()
                server.shutdown()
            finally:
                server.close()
            self.assert_stopped(server, process)

            restarted = self.start_server(directory, configuration, key, path, state_hash)
            restarted_process = restarted.process
            try:
                self.assert_locked(restarted, extension_state="disabled")
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                self.assertEqual(restarted.metrics()["accepted"], 0)
                self.assert_cookie_rejected(restarted.origin, context, left_cookie)
                state_hash = self.unlock(restarted, state_hash, path)
                self.approve_and_start(restarted)
                state_hash = restarted.state_hash
                fresh = server_client.WebSocket(restarted.origin, context,
                                           server_client.login(restarted.origin, context, configuration.tokens[0]))
                connections.callback(fresh.close)
                self.assertEqual(fresh.snapshot["view"]["items"], [])
                self.send_and_observe(fresh, None, "subject:alice", "synthetic after durable lock recovery", 0)
                self.assertEqual(restarted.metrics()["accepted"], 1)
                fresh.close()
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
            self.assertEqual(self.file_state(directory / "credentials.json"), published_configuration)
            self.assertEqual(self.file_state(directory / "checkpoint/current.json"), published_checkpoint)
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), state_hash)

    def test_unconfirmed_external_handoff_stops_locked_and_explicit_forward_recovery_handles_old_and_new(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-handoff-") as temporary, tempfile.TemporaryFile() as diagnostic:
            directory = Path(temporary)
            configuration, key, _, _, path, state_hash = self.fixture(directory)
            before = self.file_state(path)
            server = self.start_server(directory, configuration, key, path, state_hash, diagnostic=diagnostic)
            process = server.process
            decision = self.prepare(server, "unlock authorization", state_hash)
            self.recover(directory, configuration, path, key, decision, error="authorization_state_busy")
            self.assertEqual(self.file_state(path), before)
            try:
                server.process.stdin.write(("commit authorization " + "0" * 64 + "\n").encode("ascii"))
                server.process.stdin.flush()
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 1)
            finally:
                server.close()
            self.assertFalse(server.reader.is_alive())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"authorization_state_unconfirmed\n")
            self.assertEqual(self.file_state(path), before)
            self.command(self.startup_arguments(directory, configuration, path, decision.proposed_hash), key,
                         error="authorization_state_mismatch")
            wrong_key = bytes([key[0] ^ 1]) + key[1:]
            self.recover(directory, configuration, path, wrong_key, decision, error="authorization_state_integrity")
            altered = replace(decision, ciphertext=decision.ciphertext[:-1] +
                              ("0" if decision.ciphertext[-1] != "0" else "1"))
            self.recover(directory, configuration, path, key, altered, error="authorization_state_mismatch")
            self.assertEqual(self.file_state(path), before)
            self.recover(directory, configuration, path, key, decision)
            recovered = self.file_state(path)
            self.recover(directory, configuration, path, key, decision)
            self.assertEqual(self.file_state(path), recovered)
            self.command(self.state_command(directory, configuration, "--initialize-authorization-state", path), key,
                         error="authorization_state_exists")
            self.assertEqual(self.file_state(path), recovered)

            # Lost acknowledgement while locking must not let the external new
            # expectation silently accept the old unlocked snapshot at restart.
            diagnostic.seek(0)
            diagnostic.truncate()
            server = self.start_server(directory, configuration, key, path, decision.proposed_hash,
                                       diagnostic=diagnostic)
            process = server.process
            locked_decision = self.prepare(server, "lock authorization", decision.proposed_hash)
            try:
                server.process.stdin.close()
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 1)
            finally:
                server.close()
            self.assertFalse(server.reader.is_alive())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"authorization_state_unconfirmed\n")
            self.assertEqual(self.file_state(path), recovered)
            self.command(self.startup_arguments(directory, configuration, path, locked_decision.proposed_hash), key,
                         error="authorization_state_mismatch")
            self.recover(directory, configuration, path, key, locked_decision)
            restarted = self.start_server(directory, configuration, key, path, locked_decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_locked(restarted)
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)

    def test_signed_state_requirement_bad_key_context_and_stale_material_refuse_before_host_and_recover(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-state-refusal-") as temporary:
            directory = Path(temporary)
            configuration, key, root_seed, state_id, path, state_hash = self.fixture(directory)
            before = self.file_state(path)
            arguments = self.startup_arguments(directory, configuration, path, state_hash, check=True)
            self.assertEqual(self.command(arguments, key), b"authorization_key_required\nconfig_ok\n")
            missing = self.startup_arguments(directory, configuration, path, state_hash, include_state=False)
            self.assertEqual(self.command(missing, b"", error="authorization_state_required"), b"")
            repeated = self.command(self.state_command(directory, configuration, "--initialize-authorization-state", path), key)
            self.assertEqual(repeated, ("authorization_state_initialized " + state_hash + "\n").encode("ascii"))
            self.assertEqual(self.file_state(path), before)
            for invalid_key in (key[:31], key + b"\x00"):
                self.assertEqual(self.command(arguments, invalid_key, error="invalid_authorization_key"),
                                 b"authorization_key_required\n")
            wrong_key = bytes([key[0] ^ 1]) + key[1:]
            self.assertEqual(self.command(arguments, wrong_key, error="authorization_state_integrity"),
                             b"authorization_key_required\n")
            stale = self.startup_arguments(directory, configuration, path, "0" * 64)
            self.assertEqual(self.command(stale, key, error="authorization_state_mismatch"),
                             b"authorization_key_required\n")
            changed_id = ("0" if state_id[0] != "0" else "1") + state_id[1:]
            volatile = self.create_configuration(
                list(zip(("subject:alice", "subject:bob"), configuration.tokens)), root_seed,
                administrator=configuration.administrator,
            )
            self.write_configuration(directory / "credentials.json", volatile)
            self.write_checkpoint(directory, volatile)
            self.assertEqual(self.command(
                self.startup_arguments(directory, volatile, path, state_hash), b"",
                error="unexpected_authorization_state",
            ), b"")
            changed = self.create_configuration(
                list(zip(("subject:alice", "subject:bob"), configuration.tokens)), root_seed,
                administrator=configuration.administrator, authorization_state=changed_id,
            )
            self.write_configuration(directory / "credentials.json", changed)
            self.write_checkpoint(directory, changed)
            self.command(self.startup_arguments(directory, changed, path, state_hash), key,
                         error="authorization_state_integrity")
            self.write_configuration(directory / "credentials.json", configuration)
            self.write_checkpoint(directory, configuration)
            self.assertEqual(self.file_state(path), before)
            restarted = self.start_server(directory, configuration, key, path, state_hash)
            process = restarted.process
            try:
                self.assert_locked(restarted)
                self.assertEqual(self.command(arguments, key, error="authorization_state_busy"),
                                 b"authorization_key_required\n")
                self.command(self.state_command(directory, configuration, "--initialize-authorization-state", path), key,
                             error="authorization_state_busy")
                self.assert_locked(restarted)
                self.assertEqual(self.file_state(path), before)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, process)
            self.assertEqual(self.file_state(path), before)

    def test_precommit_file_permission_failure_stops_without_unlock_and_retained_candidate_recovers(self):
        with tempfile.TemporaryDirectory(prefix="ekdys-authorization-precommit-") as temporary, \
                tempfile.TemporaryFile() as diagnostic, ExitStack() as connections:
            directory = Path(temporary)
            configuration, key, _, _, path, state_hash = self.fixture(directory)
            server = self.start_server(directory, configuration, key, path, state_hash, diagnostic=diagnostic)
            process = server.process
            try:
                state_hash = self.unlock(server, state_hash, path)
                self.approve_and_start(server)
                state_hash = server.state_hash
                context = self.tls_context(directory)
                websocket = server_client.WebSocket(server.origin, context,
                                               server_client.login(server.origin, context, configuration.tokens[0]))
                connections.callback(websocket.close)
                self.send_and_observe(websocket, None, "subject:alice", "synthetic before failed lock commit", 0)
                before = self.file_state(path)
                decision = self.prepare(server, "lock authorization", state_hash)
                self.assertEqual(websocket.read_json(), {
                    "version": 1, "kind": "unavailable", "code": "authorization_locked",
                })
                # An uncooperative local permission change bypasses the
                # cooperative directory lease. The real precommit reader must
                # refuse it before replacing the encrypted authority file.
                path.chmod(0o644)
                server.process.stdin.write(("commit authorization " + decision.proposed_hash + "\n").encode("ascii"))
                server.process.stdin.flush()
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 1)
                websocket.close()
            finally:
                server.close()
            self.assertFalse(server.reader.is_alive())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)
            diagnostic.seek(0)
            self.assertEqual(diagnostic.read(1025), b"authorization_state_permissions\n")
            self.assertEqual(path.read_bytes(), before[0])
            # Restore only the fixture's private mode, never roll back data or
            # silently restore grants. The separately retained new expectation
            # still refuses the old snapshot until explicit forward recovery.
            path.chmod(0o600)
            self.assertEqual(self.file_state(path), before)
            self.command(self.startup_arguments(directory, configuration, path, decision.proposed_hash), key,
                         error="authorization_state_mismatch")
            self.recover(directory, configuration, path, key, decision)
            restarted = self.start_server(directory, configuration, key, path, decision.proposed_hash)
            restarted_process = restarted.process
            try:
                self.assert_locked(restarted)
                self.assertEqual(restarted.metrics()["application_execution"]["count"], 0)
                restarted.shutdown()
            finally:
                restarted.close()
            self.assert_stopped(restarted, restarted_process)
