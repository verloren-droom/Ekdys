"""Connection-time peer checks, bounded delivery and a real Host recovery.

The trusted test launcher knows its independent client's PID before accept.
Client responses reach the Host through a test-owned anonymous relay pipe;
this is deliberately not evidence of an unforwardable recipient or current
FD ownership. The explicit FD-transfer case demonstrates that limitation.
The system-source checks stop before custody access: they verify peer-first
and same-owner refusal, without claiming different-UID system delivery.
"""
from contextlib import ExitStack
import array
import os
from pathlib import Path
import secrets
import selectors
import socket
import subprocess
import sys
import tempfile
import time
import unittest

if os.name == "posix":
    import fcntl

from scripts.tests import test_provider_record as records


CLIENT_SOURCE = '''import array
import os
import socket
import sys

response = bytearray(193)
control = bytearray(1)
try:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
        channel.connect(sys.argv[1])
        mode = sys.argv[2]
        if mode == "transfer":
            channel.sendmsg([b"R"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS,
                                      array.array("i", [channel.fileno()]))])
            channel.close()
            os.readv(0, [control])
        elif mode == "hold":
            os.readv(0, [control])
        else:
            count = 0
            while count < len(response):
                amount = channel.recv_into(memoryview(response)[count:])
                if not amount:
                    break
                count += amount
            expected = 192 if mode == "receive" else 0
            if count != expected:
                raise SystemExit(91)
            if count:
                sys.stdout.buffer.write(memoryview(response)[:count])
                sys.stdout.buffer.flush()
finally:
    response[:] = bytes(len(response))
    control[:] = bytes(len(control))
'''


class _ProviderPeerFixture(records._ProviderRecordFixture):
    def peer_arguments(self, record, uid, pid, *, provider=records.PROVIDER, budget_ms=5000):
        return ["--supply-peer", str(budget_ms), str(uid), str(pid), provider, record.path,
                record.record_hash, record.deployment, record.snapshot_hash,
                record.purposes, record.caller_key]

    def system_arguments(self, record, uid, pid, credential_file, *, provider=records.PROVIDER,
                         budget_ms=5000):
        # Public placeholders must remain unused in the owner-conflict case.
        # No credential hash or secret is supplied through argv.
        return ["--supply-system", str(budget_ms), str(uid), str(pid), sys.executable,
                credential_file, "ekdys-provider", provider, record.path, record.deployment,
                record.snapshot_hash, record.purposes, record.caller_key]

    def read_client(self, process, deadline):
        buffers = (bytearray(193), bytearray(1025))
        counts = [0, 0]
        try:
            with selectors.DefaultSelector() as ready:
                for index, stream in enumerate((process.stdout, process.stderr)):
                    ready.register(stream, selectors.EVENT_READ, index)
                while ready.get_map():
                    events = ready.select(records._remaining(deadline))
                    if not events:
                        raise RuntimeError("provider_peer_test_deadline")
                    for key, _ in events:
                        index = key.data
                        with memoryview(buffers[index])[counts[index]:] as available:
                            amount = os.readv(key.fd, [available])
                        if not amount:
                            ready.unregister(key.fileobj)
                            continue
                        counts[index] += amount
                        if counts[index] == len(buffers[index]):
                            raise RuntimeError("provider_peer_client_output_limit")
            process.wait(timeout=records._remaining(deadline))
            self.assertTrue(counts[1] == 0, "provider_peer_client_diagnostic")
            return bytearray(memoryview(buffers[0])[:counts[0]])
        finally:
            for buffer in buffers:
                buffer[:] = bytes(len(buffer))

    def receive_transferred_channel(self, channel, deadline):
        descriptors = []
        channel.settimeout(records._remaining(deadline))
        try:
            width = array.array("i").itemsize
            message, ancillary, flags, _ = channel.recvmsg(1, socket.CMSG_SPACE(width))
            for level, kind, data in ancillary:
                if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                    values = array.array("i")
                    values.frombytes(data[:len(data) - len(data) % width])
                    descriptors.extend(values)
            self.assertFalse(flags & (socket.MSG_CTRUNC | socket.MSG_TRUNC),
                             "provider_peer_transfer_truncated")
            self.assertTrue(message == b"R" and len(ancillary) == 1
                            and ancillary[0][:2] == (socket.SOL_SOCKET, socket.SCM_RIGHTS)
                            and len(ancillary[0][2]) == width and len(descriptors) == 1,
                            "provider_peer_transfer_descriptor")
            transferred = socket.socket(fileno=descriptors[0])
            descriptors.pop()
            try:
                transferred.settimeout(records._remaining(deadline))
            except BaseException:
                transferred.close()
                raise
            return transferred
        finally:
            channel.settimeout(None)
            for descriptor in descriptors:
                os.close(descriptor)

    def peer_supply(self, record, master, request, *, scenario="ready", provider=records.PROVIDER,
                    timeout=5, caller_seed=records.CALLER_SEED):
        errors = {"wrong-uid": "provider_peer_denied", "wrong-pid": "provider_peer_denied",
                  "system-wrong-pid": "provider_peer_denied",
                  "owner-conflict": "provider_peer_owner_conflict",
                  "no-eof": "provider_process_timeout", "short-eof": "invalid_provider_record_input",
                  "disconnect": "provider_record_output", "backpressure": "provider_process_timeout"}
        self.assertIn(scenario, ("ready", "transfer", *errors))
        expected = errors.get(scenario)
        mode = ("transfer" if scenario == "transfer" else "hold"
                if scenario in ("disconnect", "backpressure") else "receive" if expected is None else "empty")
        seed = bytearray.fromhex(caller_seed) if isinstance(caller_seed, str) else bytearray(caller_seed)
        frame = records._input(request, seed, master)
        result = None
        deadline = time.monotonic() + timeout
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-peer-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                script = directory / "client.py"
                script.write_text(CLIENT_SOURCE)
                script.chmod(0o600)
                listener = owners.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
                address = directory / "s"
                listener.bind(str(address))
                listener.listen(1)
                listener.settimeout(records._remaining(deadline))

                def exchange(client):
                    nonlocal result
                    # Expectations precede accept and all request/peer data.
                    uid, pid = os.geteuid(), client.pid
                    if scenario == "wrong-uid":
                        uid = uid + 1 if uid < 4294967294 else uid - 1
                    if scenario in ("wrong-pid", "system-wrong-pid"):
                        pid = pid + 1 if pid < 2147483647 else pid - 1
                    connection, _ = listener.accept()
                    transferred = None
                    with connection:
                        if scenario == "transfer":
                            transferred = owners.enter_context(self.receive_transferred_channel(connection, deadline))
                        budget = 300 if scenario == "no-eof" else 1000 if scenario == "backpressure" else max(
                            1, min(5000, int(records._remaining(deadline) * 1000)))
                        arguments = self.peer_arguments(record, uid, pid, provider=provider, budget_ms=budget)
                        if scenario in ("owner-conflict", "system-wrong-pid"):
                            # A genuine peer validates before the distinct
                            # provider/recipient-owner requirement. Keep input
                            # open and send neither request nor key material.
                            credential_file = directory / "unread.credential"
                            arguments = self.system_arguments(record, uid, pid, credential_file,
                                                              provider=provider, budget_ms=budget)
                            refused = self.provider_command(
                                arguments, stdout_file=connection, error=expected,
                                timeout=records._remaining(deadline), strip_challenge=False,
                            )
                            self.assertFalse(credential_file.exists(), "system_preflight_created_credential")
                        elif scenario in ("wrong-uid", "wrong-pid"):
                            refused = self.provider_command(
                                arguments, stdout_file=connection, error=expected,
                                timeout=records._remaining(deadline), strip_challenge=False,
                            )
                        elif scenario == "no-eof":
                            source_read, source_write = os.pipe()
                            with os.fdopen(source_read, "rb", buffering=0) as source, \
                                    os.fdopen(source_write, "wb", buffering=0):
                                flags = fcntl.fcntl(source, fcntl.F_GETFL)
                                refused = self.provider_command(
                                    arguments, stdin_file=source, stdout_file=connection, error=expected,
                                    timeout=records._remaining(deadline), strip_challenge=False,
                                )
                                self.assertEqual(fcntl.fcntl(source, fcntl.F_GETFL), flags)
                        elif scenario in ("disconnect", "backpressure"):
                            source_read, source_write = os.pipe()
                            with os.fdopen(source_read, "rb", buffering=0) as source, \
                                    os.fdopen(source_write, "wb", buffering=0) as producer:
                                if scenario == "backpressure":
                                    connection.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4096)
                                    self.assertGreater(self.fill_pipe(connection.fileno()), 0)
                                flags = fcntl.fcntl(connection, fcntl.F_GETFL)
                                reached_output = False

                                def deliver(process, command_deadline):
                                    nonlocal reached_output
                                    while not fcntl.fcntl(source, fcntl.F_GETFL) & os.O_NONBLOCK:
                                        if process.poll() is not None:
                                            raise RuntimeError("provider_peer_input_stage_missing")
                                        time.sleep(min(0.001, records._remaining(command_deadline)))
                                    if scenario == "disconnect":
                                        client.stdin.close()
                                        client.stdin = None
                                        client.wait(timeout=records._remaining(command_deadline))
                                    self.assertEqual(producer.write(frame), len(frame))
                                    producer.close()
                                    if scenario == "backpressure":
                                        while not fcntl.fcntl(connection, fcntl.F_GETFL) & os.O_NONBLOCK:
                                            if process.poll() is not None:
                                                raise RuntimeError("provider_peer_output_stage_missing")
                                            time.sleep(min(0.001, records._remaining(command_deadline)))
                                        reached_output = True

                                refused = self.provider_command(
                                    arguments, stdin_file=source, stdout_file=connection, before_input=deliver,
                                    error=expected, timeout=records._remaining(deadline), strip_challenge=False,
                                )
                                if scenario == "backpressure":
                                    self.assertTrue(reached_output, "provider_peer_output_stage_missing")
                                self.assertEqual(fcntl.fcntl(connection, fcntl.F_GETFL), flags)
                        else:
                            supplied = bytearray(memoryview(frame)[:-1]) if scenario == "short-eof" else bytearray(frame)
                            refused = self.provider_command(
                                arguments, supplied, stdout_file=connection, error=expected,
                                timeout=records._remaining(deadline), strip_challenge=False,
                            )
                        try:
                            self.assertTrue(len(refused) == 0, "provider_peer_duplicate_response")
                        finally:
                            refused[:] = bytes(len(refused))
                    if transferred is not None:
                        # The original connecting child is still alive while
                        # this parent reads. Passing the creator PID succeeds;
                        # this does not identify the FD's current holder.
                        response = bytearray(193)
                        count = 0
                        try:
                            with transferred:
                                while count < len(response):
                                    amount = transferred.recv_into(memoryview(response)[count:])
                                    if not amount:
                                        break
                                    count += amount
                            self.assertTrue(count == 192, "provider_peer_transferred_response_length")
                            result = bytearray(memoryview(response)[:count])
                        finally:
                            response[:] = bytes(len(response))
                    if client.stdin is not None:
                        client.stdin.close()
                        client.stdin = None
                    received = self.read_client(client, deadline)
                    if transferred is None:
                        result = received
                    else:
                        try:
                            self.assertTrue(len(received) == 0, "provider_peer_transfer_relay_output")
                        finally:
                            received[:] = bytes(len(received))
                    self.assertTrue(len(result) == (192 if expected is None else 0),
                                    "provider_peer_response_length")
                    return result

                (result, code, outlived) = records.subjects.run_process_group(
                    [sys.executable, str(script), str(address), mode], exchange,
                    cwd=records.durable.ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE, bufsize=0,
                )
                self.assertFalse(outlived, "provider_peer_client_outlived_owner")
                self.assertTrue(code == 0, "provider_peer_client_failed")
                return result
        except BaseException:
            if result is not None:
                result[:] = bytes(len(result))
            raise
        finally:
            seed[:] = bytes(len(seed))
            frame[:] = bytes(len(frame))

    def fetch(self, record, master, request, *, timeout=5, caller_seed=records.CALLER_SEED):
        return self.peer_supply(record, master, request, timeout=timeout, caller_seed=caller_seed)


@unittest.skipUnless(os.name == "posix" and sys.platform in ("darwin", "linux"),
                     "connected peer credentials require macOS or Linux")
class ProviderPeerFlowTests(_ProviderPeerFixture):
    def test_peer_preflight_refusals_delivery_limits_and_host_recovery_preserve_recipient_boundaries(self):
        master, wrapping_key = (bytearray(secrets.token_bytes(32)) for _ in range(2))
        seed = bytearray.fromhex(records.TEST_SEED)
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-peer-host-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
                snapshot = self.credentials_directory(directory) / "selected.enc"
                deployment = secrets.token_hex(16)
                snapshot_hash = self.seal_credentials(
                    directory, state, snapshot, deployment, configuration, state_id,
                    state_hash, wrapping_key, data_key,
                )
                record_directory = directory / "provider"
                record_directory.mkdir(mode=0o700)
                record = self.seal_record(record_directory / "record.enc", deployment, snapshot_hash,
                                          master, seed, wrapping_key)
                protected = (self.protected_files(directory, state), self.file_state(snapshot),
                             self.file_state(record.path))
                marker = directory / "unexpected-fetch.invoked"
                unexpected = directory / "unexpected-fetch"
                unexpected.write_text(f"#!{sys.executable}\nfrom pathlib import Path\nPath({str(marker)!r}).write_text('spawned')\n")
                unexpected.chmod(0o700)
                arguments = self.peer_arguments(record, os.geteuid(), os.getpid(), provider=unexpected)
                help_output = self.provider_command(["--help-supply"], strip_challenge=False)
                try:
                    self.assertLessEqual(len(help_output), 1024)
                    self.assertIn(b"--supply TIMEOUT_MS ", help_output)
                    self.assertIn(b"--supply-peer TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID ", help_output)
                    self.assertIn(b"--supply-system TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID ", help_output)
                finally:
                    help_output[:] = bytes(len(help_output))
                for uid, pid in (("4294967295", "1"), ("4294967296", "1"), ("+1", "1"),
                                 ("١", "1"), ("", "1"), ("0", "0"), ("0", "-1"),
                                 ("0", "2147483648"), ("0", "+1")):
                    refused = self.provider_command(
                        [*arguments[:2], uid, pid, *arguments[4:]],
                        error="invalid_provider_peer_identity", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                for index, value, error in (
                    (6, "invalid", "invalid_provider_record_hash"),
                    (7, "0" * 32, "invalid_provider_record_deployment"),
                    (8, "0" * 64, "invalid_provider_record_snapshot"),
                    (9, "startup,recovery", "invalid_provider_record_purposes"),
                    (10, "0" * 64, "invalid_provider_call_key"),
                ):
                    invalid = [*arguments[:index], value, *arguments[index + 1:]]
                    refused = self.provider_command(invalid, error=error, strip_challenge=False)
                    refused[:] = bytes(len(refused))
                refused = self.provider_command(arguments, error="provider_peer_requires_stream",
                                                strip_challenge=False)
                refused[:] = bytes(len(refused))
                with tempfile.TemporaryFile() as regular:
                    refused = self.provider_command(arguments, stdout_file=regular,
                                                    error="provider_peer_requires_stream", strip_challenge=False)
                    refused[:] = bytes(len(refused))
                    self.assertEqual(regular.tell(), 0)
                with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener, \
                        socket.socket(socket.AF_INET, socket.SOCK_STREAM) as client:
                    listener.bind(("127.0.0.1", 0))
                    listener.listen(1)
                    client.connect(listener.getsockname())
                    connection, _ = listener.accept()
                    with connection:
                        refused = self.provider_command(arguments, stdout_file=connection,
                                                        error="provider_peer_requires_stream", strip_challenge=False)
                        refused[:] = bytes(len(refused))
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as unconnected:
                    refused = self.provider_command(arguments, stdout_file=unconnected,
                                                    error="provider_peer_requires_stream", strip_challenge=False)
                    refused[:] = bytes(len(refused))
                self.assertFalse(marker.exists(), "peer_preflight_spawned_fetch")
                query = records._request(deployment, snapshot_hash)
                for scenario in ("wrong-uid", "wrong-pid"):
                    refused = self.peer_supply(record, master, query, scenario=scenario, provider=unexpected)
                    refused[:] = bytes(len(refused))
                    self.assertFalse(marker.exists(), "peer_identity_spawned_fetch")
                for scenario in ("system-wrong-pid", "owner-conflict"):
                    refused = self.peer_supply(record, master, query, scenario=scenario, provider=unexpected)
                    refused[:] = bytes(len(refused))
                    self.assertFalse(marker.exists(), "system_preflight_spawned_fetch")
                for scenario in ("no-eof", "short-eof", "disconnect", "backpressure"):
                    refused = self.peer_supply(record, master, query, scenario=scenario)
                    refused[:] = bytes(len(refused))
                for scenario in ("transfer", "ready"):
                    response = self.peer_supply(record, master, query, scenario=scenario)
                    try:
                        self.assertTrue(memoryview(response)[64:96] == memoryview(wrapping_key),
                                        "provider_peer_changed_supplied_root")
                    finally:
                        response[:] = bytes(len(response))
                self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot),
                                  self.file_state(record.path)), protected)
                # A valid local peer cannot replace the Host's independent
                # response signer pin or its fresh one-use nonce.
                self.check_backend(directory, state, snapshot, record, master,
                                   provider_key=records.CALLER_KEY, error="startup_provider_signature")
                replay = self.check_backend(directory, state, snapshot, record, master, retain=True)
                try:
                    self.check_backend(directory, state, snapshot, record, master,
                                       replay=replay, error="startup_provider_challenge")
                finally:
                    replay[:] = bytes(len(replay))
                self.check_backend(directory, state, snapshot, record, master)
                context = self.tls_context(directory)
                server = self.start_record_server(directory, configuration, state, state_hash,
                                                  snapshot, record, master)
                process = server.process
                self.assert_locked(server)
                self.unlock(server, state_hash, state)
                self.approve_and_start(server)
                _, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic peer recovery", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic peer recovery reply", 0)
                left.close()
                right.close()
                server.shutdown()
                self.assert_stopped(server, process)
                self.assertEqual(self.file_state(snapshot), protected[1])
                self.assertEqual(self.file_state(record.path), protected[2])
        finally:
            for secret in (master, wrapping_key, seed):
                secret[:] = bytes(len(secret))
