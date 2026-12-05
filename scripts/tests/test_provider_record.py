"""Real encrypted provider processes, exact selection and fresh Host approval."""
from contextlib import ExitStack
from dataclasses import dataclass, replace
import array
import ctypes
import hashlib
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

from scripts.ekdys_tools.rust_toolchain import cargo_target_dir
from scripts.tests import provider_exchange
from scripts.tests import provider_signing
from scripts.tests import test_startup_credentials as credentials


durable = credentials.durable
subjects = durable.subjects
server_fixture = durable.server_fixture
PROVIDER = cargo_target_dir(os.environ) / "debug/ekdys-key-provider"
TEST_SEED = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60"
# RFC 8032 test 2 is a separate public synthetic identity from the provider signer.
CALLER_SEED = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb"
CALLER_KEY = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
CALL_CHALLENGE = b"provider_call_challenge "


def _call_challenge(line):
    if not line.startswith(CALL_CHALLENGE) or not line.endswith(b"\n"):
        raise RuntimeError("provider_record_test_challenge")
    encoded = line[len(CALL_CHALLENGE):-1]
    if len(encoded) != 480 or any(byte not in b"0123456789abcdef" for byte in encoded):
        raise RuntimeError("provider_record_test_challenge")
    frame = bytes.fromhex(encoded.decode("ascii"))
    if frame[:8] != b"EKDYSCAL" or frame[8:16] != bytes(8):
        raise RuntimeError("provider_record_test_challenge")
    return frame


def _sign_unrestricted_caller(challenge, seed):
    """Test-only signer bypassing selection policy to check final record bindings.

    Normal controller flows use the real --authorize process instead. This
    deliberately privileged fixture never represents independent approval.
    """
    library = provider_signing._library()
    caller_seed = bytearray.fromhex(seed)
    message = _input(b"Ekdys provider caller proof\0\x01", challenge)
    key = context = None
    try:
        seed_view = (ctypes.c_ubyte * 32).from_buffer(caller_seed)
        key = library.EVP_PKEY_new_raw_private_key_ex(None, b"ED25519", None, seed_view, 32)
        if not key:
            raise RuntimeError("provider_caller_fixture_key")
        context = library.EVP_MD_CTX_new()
        if not context or library.EVP_DigestSignInit(context, None, None, None, key) != 1:
            raise RuntimeError("provider_caller_fixture_sign_init")
        signature = (ctypes.c_ubyte * 64)()
        length = ctypes.c_size_t(64)
        view = (ctypes.c_ubyte * len(message)).from_buffer(message)
        if (library.EVP_DigestSign(context, signature, ctypes.byref(length), view, len(message)) != 1
                or length.value != 64):
            raise RuntimeError("provider_caller_fixture_sign")
        return bytearray(signature)
    finally:
        if context:
            library.EVP_MD_CTX_free(context)
        if key:
            library.EVP_PKEY_free(key)
        caller_seed[:] = bytes(len(caller_seed))
        message[:] = bytes(len(message))


def _public_key(seed):
    """Derive a test identity without serializing its mutable seed."""
    library = provider_signing._library()
    view = (ctypes.c_ubyte * 32).from_buffer(seed)
    key = library.EVP_PKEY_new_raw_private_key_ex(None, b"ED25519", None, view, 32)
    if not key:
        raise RuntimeError("provider_identity_fixture_key")
    try:
        public = (ctypes.c_ubyte * 32)()
        size = ctypes.c_size_t(32)
        if (library.EVP_PKEY_get_raw_public_key(key, public, ctypes.byref(size)) != 1
                or size.value != 32):
            raise RuntimeError("provider_identity_fixture_public_key")
        return bytes(public).hex()
    finally:
        library.EVP_PKEY_free(key)


def _remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise RuntimeError("provider_record_test_deadline")
    return seconds


def _input(*parts):
    result = bytearray()
    for part in parts:
        result.extend(part)
    return result


def _request(deployment, snapshot_hash, *, purpose=1):
    # Independent wire encoding: no production parser or response signer.
    return (b"EKDYSREQ" + bytes([purpose]) + bytes(7) + bytes.fromhex(snapshot_hash)
            + hashlib.sha256(bytes.fromhex(deployment)).digest() + secrets.token_bytes(32))


@dataclass(frozen=True)
class _Record:
    path: Path
    record_hash: str
    deployment: str
    snapshot_hash: str
    public_key: str
    caller_key: str
    purposes: str


class _RecordServerProcess(durable._DurableServerProcess):
    """The controller forgets its fetch closure once startup has consumed it."""
    def __init__(self, *arguments, fetch, **options):
        self.fetch = fetch
        try:
            super().__init__(*arguments, authorization_key=None, **options)
        finally:
            del self.fetch

    def authenticate_control(self, server, administrator):
        deadline = time.monotonic() + 5
        if self.line(timeout=_remaining(deadline)) != "startup_provider_required":
            raise RuntimeError("provider_record_startup_prompt")
        request = provider_exchange.request_bytes(self.line(timeout=_remaining(deadline)))
        response = self.fetch(request, _remaining(deadline))
        try:
            self.process.stdin.write(response)
            self.process.stdin.flush()
        finally:
            response[:] = bytes(len(response))
        server_fixture.ServerProcess.authenticate_control(self, server, administrator)


class _ProviderRecordFixture(durable._AuthorizationStateFixture):
    credentials_directory = staticmethod(credentials.StartupCredentialsFlowTests.credentials_directory)
    protected_files = credentials.StartupCredentialsFlowTests.protected_files
    seal_arguments = staticmethod(credentials.StartupCredentialsFlowTests.seal_arguments)
    seal_credentials = credentials.StartupCredentialsFlowTests.seal_credentials
    credentials_arguments = staticmethod(credentials.StartupCredentialsFlowTests.credentials_arguments)

    def provider_command(self, arguments, request=None, *, error=None, stdin_file=None,
                         stdout_file=None, stderr_file=None, timeout=5, challenge=None,
                         strip_challenge=True, before_input=None):
        """Keep secret input/output in bounded mutable buffers and real pipes."""
        self.assertTrue(PROVIDER.is_file(), "build current provider binary before this journey")
        buffers = [bytearray(4097), bytearray(1025)]
        counts = [0, 0]
        result = None
        diagnostic = None
        deadline = time.monotonic() + timeout

        def exchange(process):
            nonlocal result, diagnostic
            if before_input is not None:
                before_input(process, deadline)
            if request is not None:
                process.stdin.write(request)
                if challenge is None:
                    process.stdin.close()
                    process.stdin = None
            answered = False
            with selectors.DefaultSelector() as readiness:
                for index, stream in enumerate((process.stdout, process.stderr)):
                    if stream is not None:
                        readiness.register(stream, selectors.EVENT_READ, index)
                while readiness.get_map():
                    ready = readiness.select(_remaining(deadline))
                    if not ready:
                        raise RuntimeError("provider_record_test_deadline")
                    for key, _ in ready:
                        index = key.data
                        with memoryview(buffers[index])[counts[index]:] as available:
                            size = os.readv(key.fd, [available])
                        if not size:
                            readiness.unregister(key.fileobj)
                            continue
                        counts[index] += size
                        if counts[index] == len(buffers[index]):
                            raise RuntimeError("provider_record_test_output_limit")
                        if index == 0 and challenge is not None and not answered:
                            captured = memoryview(buffers[0])[:counts[0]]
                            end = bytes(captured).find(b"\n")
                            if end >= 0:
                                frame = _call_challenge(bytes(captured[:end + 1]))
                                answered = True
                                response = challenge(frame, _remaining(deadline))
                                try:
                                    if response is not None:
                                        process.stdin.write(response)
                                finally:
                                    if response is not None:
                                        response[:] = bytes(len(response))
                                    process.stdin.close()
                                    process.stdin = None
                process.wait(timeout=_remaining(deadline))
            # Bind copies to this owner before group cleanup can raise.
            offset = 0
            if strip_challenge and buffers[0][:len(CALL_CHALLENGE)] == CALL_CHALLENGE:
                end = buffers[0].find(b"\n", 0, counts[0])
                if end < 0:
                    raise RuntimeError("provider_record_test_incomplete_challenge")
                _call_challenge(bytes(memoryview(buffers[0])[:end + 1]))
                offset = end + 1
            result = bytearray(memoryview(buffers[0])[offset:counts[0]])
            diagnostic = bytearray(memoryview(buffers[1])[:counts[1]])
            return result, diagnostic

        try:
            (result, diagnostic), code, outlived = subjects.run_process_group(
                [str(PROVIDER), *map(str, arguments)], exchange, cwd=durable.ROOT,
                stdin=subprocess.PIPE if stdin_file is None else stdin_file,
                stdout=subprocess.PIPE if stdout_file is None else stdout_file,
                stderr=subprocess.PIPE if stderr_file is None else stderr_file, bufsize=0,
            )
            self.assertFalse(outlived, "provider_record_child_outlived_owner")
            self.assertEqual(code, 0 if error is None else 1)
            expected = b"" if error is None or stderr_file is not None else (error + "\n").encode("ascii")
            self.assertTrue(diagnostic == expected, "provider_record_diagnostic_unexpected")
            if error is not None:
                self.assertFalse(result, "provider_record_failure_returned_secret_output")
            return result
        except BaseException:
            if result is not None:
                result[:] = bytes(len(result))
            raise
        finally:
            for buffer in buffers:
                buffer[:] = bytes(len(buffer))
            if diagnostic is not None:
                diagnostic[:] = bytes(len(diagnostic))
            if request is not None:
                request[:] = bytes(len(request))

    def seal_record(self, path, deployment, snapshot_hash, master, seed, root,
                    *, purposes="startup", caller_key=CALLER_KEY, error=None, stdout_file=None):
        output = self.provider_command(
            ["--seal", path, deployment, snapshot_hash, purposes, caller_key], _input(master, seed, root),
            error=error, stdout_file=stdout_file,
        )
        try:
            if error is not None:
                return None
            return self.record_receipt(path, deployment, snapshot_hash, output,
                                       "provider_record_ready", provider_signing.public_key(),
                                       (master, seed, root), caller_key, purposes)
        finally:
            output[:] = bytes(len(output))

    def seal_refusal(self, path, deployment, snapshot_hash, master, seed, status,
                     *, purposes="startup", caller_key=CALLER_KEY, error=None, stdout_file=None):
        output = self.provider_command(
            ["--seal-refusal", path, deployment, snapshot_hash, purposes, caller_key, status],
            _input(master, seed), error=error, stdout_file=stdout_file,
        )
        try:
            if error is not None:
                return None
            return self.record_receipt(path, deployment, snapshot_hash, output,
                                       "provider_record_refusal_sealed", provider_signing.public_key(),
                                       (master, seed), caller_key, purposes)
        finally:
            output[:] = bytes(len(output))

    def rewrap_record(self, source, destination, old_master, new_master, *, error=None,
                      stdout_file=None):
        output = self.provider_command(
            ["--rewrap", source.path, source.record_hash, source.deployment, destination],
            _input(old_master, new_master), error=error, stdout_file=stdout_file,
        )
        try:
            if error is not None:
                return None
            return self.record_receipt(destination, source.deployment, source.snapshot_hash, output,
                                       "provider_record_rewrapped", source.public_key,
                                       (old_master, new_master), source.caller_key, source.purposes)
        finally:
            output[:] = bytes(len(output))

    def replace_identity_record(self, source, destination, old_master, new_master, signing_seed,
                                *, caller_key, public_key, error=None, stdout_file=None):
        output = self.provider_command(
            ["--replace-identity", source.path, source.record_hash, source.deployment,
             destination, caller_key], _input(old_master, new_master, signing_seed),
            error=error, stdout_file=stdout_file,
        )
        try:
            if error is not None:
                return None
            return self.record_receipt(
                destination, source.deployment, source.snapshot_hash, output,
                "provider_record_identity_replaced", public_key,
                (old_master, new_master, signing_seed), caller_key, source.purposes,
            )
        finally:
            output[:] = bytes(len(output))

    def record_receipt(self, path, deployment, snapshot_hash, output, label, expected_public_key,
                       supplied_keys, caller_key, purposes):
        for secret in supplied_keys:
            self.assertFalse(secret in output or secret.hex().encode("ascii") in output,
                             "provider_record_receipt_contains_secret")
        self.assertTrue(output.endswith(b"\n"), "provider_record_receipt_incomplete")
        self.assertEqual(output.count(b"\n"), 1)
        fields = output[:-1].decode("ascii").split(" ")
        self.assertEqual(len(fields), 3)
        self.assertEqual(fields[0], label)
        record_hash, public_key = fields[1:]
        self.assertTrue(server_fixture._lower_hex(record_hash, 64))
        self.assertEqual(public_key, expected_public_key)
        ciphertext = path.read_bytes()
        self.assertEqual(len(ciphertext), 416)
        self.assertTrue(server_fixture._lower_hex(ciphertext.decode("ascii"), 416))
        self.assertEqual(hashlib.sha256(ciphertext).hexdigest(), record_hash)
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertEqual(path.stat().st_nlink, 1)
        for secret in supplied_keys:
            self.assertFalse(secret in ciphertext or secret.hex().encode("ascii") in ciphertext,
                             "provider_record_ciphertext_contains_secret")
        return _Record(path, record_hash, deployment, snapshot_hash, public_key, caller_key, purposes)

    def authorize(self, record, challenge, *, error=None, timeout=5, seed=CALLER_SEED):
        caller_seed = bytearray.fromhex(seed) if isinstance(seed, str) else bytearray(seed)
        try:
            output = self.provider_command(
                ["--authorize", record.record_hash, record.deployment, record.snapshot_hash, record.purposes],
                _input(caller_seed, challenge), error=error, timeout=timeout,
            )
            if error is None:
                self.assertEqual(len(output), 64)
            return output
        finally:
            caller_seed[:] = bytes(len(caller_seed))

    def fetch(self, record, master, request, *, error=None, timeout=5, caller_key=None,
              caller_seed=CALLER_SEED, proof=None, retain_proof=None, send_master=True,
              unrestricted_test_signer=False):
        # These selections were retained independently when sealing/rewrapping,
        # not learned from the fetch process's public challenge.
        def approve(challenge, remaining):
            selected_proof = (bytearray(proof) if proof is not None else
                              _sign_unrestricted_caller(challenge, caller_seed) if unrestricted_test_signer else
                              self.authorize(record, challenge, timeout=remaining, seed=caller_seed))
            try:
                if retain_proof is not None:
                    retain_proof.extend(selected_proof)
                return _input(selected_proof, master) if send_master else bytearray(selected_proof)
            finally:
                selected_proof[:] = bytes(len(selected_proof))

        output = self.provider_command(
            ["--fetch", record.path, record.record_hash, record.deployment,
             record.caller_key if caller_key is None else caller_key],
            bytearray(request), error=error, timeout=timeout, challenge=approve,
        )
        try:
            if error is None:
                self.assertEqual(len(output), 192)
                self.assertTrue(output[:8] == b"EKDYSKEY", "provider_record_response_header")
            return output
        except BaseException:
            output[:] = bytes(len(output))
            raise

    def supply(self, record, master, request, *, error=None, timeout=5, caller_seed=CALLER_SEED,
               provider=PROVIDER, budget_ms=None):
        """Keep the controller's selection independent of the Rust bridge."""
        seed = bytearray.fromhex(caller_seed) if isinstance(caller_seed, str) else bytearray(caller_seed)
        output = None
        try:
            budget = max(1, min(5000, int(timeout * 1000))) if budget_ms is None else budget_ms
            output = self.provider_command(
                ["--supply", str(budget), provider, record.path, record.record_hash, record.deployment,
                 record.snapshot_hash, record.purposes, record.caller_key],
                _input(request, seed, master), error=error, timeout=timeout, strip_challenge=False,
            )
            if error is None:
                # No public child challenge or other extra bytes may escape
                # this entry point alongside the exact signed response.
                self.assertEqual(len(output), 192)
                self.assertTrue(output[:8] == b"EKDYSKEY", "provider_supply_response_header")
                self.assertFalse(seed in output or master in output,
                                 "provider_supply_returned_controller_secret")
            return output
        except BaseException:
            if output is not None:
                output[:] = bytes(len(output))
            raise
        finally:
            seed[:] = bytes(len(seed))

    def fault_provider(self, directory, mode, *, observer=None):
        """A private executable with public behavior, never embedded secrets."""
        self.assertIn(mode, ("nonce", "early-stderr", "overflow", "stderr", "stall"))
        path = directory / ("fault-provider-" + mode)
        source = f"#!{sys.executable}\nMODE = {mode!r}\nOBSERVER = {str(observer) if observer else None!r}\n"
        source += '''import array
import os
import secrets
import socket
import sys

def read_exact(buffer):
    count = 0
    while count < len(buffer):
        amount = os.readv(0, [memoryview(buffer)[count:]])
        if not amount:
            break
        count += amount
    return count

request = bytearray(112)
secret = bytearray(96)
suffix = bytearray(1)
try:
    if read_exact(request) != len(request):
        raise SystemExit(91)
    if MODE == "stall":
        # No challenge means no proof/master. The real bridge deadline owns
        # cancellation of this blocked anonymous read and child process.
        read_exact(secret)
        raise SystemExit(93)
    challenge = bytearray(b"EKDYSCAL" + bytes(8))
    challenge.extend(bytes.fromhex(sys.argv[3]))
    challenge.extend(bytes.fromhex(sys.argv[4]))
    challenge.extend(request)
    challenge.extend(secrets.token_bytes(32))
    challenge.extend(bytes.fromhex(sys.argv[5]))
    if MODE in ("nonce", "early-stderr"):
        # Preserve unread proof/master before either public failure signal.
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as observer:
            observer.connect(OBSERVER)
            observer.sendmsg([b"R"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [0]))])
    if MODE == "nonce":
        # Valid metadata/provider nonce, changed original request nonce.
        challenge[144] ^= 1
    elif MODE == "early-stderr":
        sys.stderr.write("synthetic_provider_early_diagnostic\\n")
        sys.stderr.flush()
    sys.stdout.buffer.write(b"provider_call_challenge " + challenge.hex().encode("ascii") + b"\\n")
    sys.stdout.buffer.flush()
    if MODE in ("nonce", "early-stderr"):
        # The controller owns the other read FD. Never consume bytes that
        # must remain observable if an incorrect bridge sends any secrets.
        raise SystemExit(0)
    if read_exact(secret) != len(secret) or read_exact(suffix):
        raise SystemExit(92)
    if MODE == "overflow":
        sys.stdout.buffer.write(bytes(193))
    elif MODE == "stderr":
        sys.stderr.write("synthetic_provider_private_diagnostic\\n")
        sys.stderr.flush()
        sys.stdout.buffer.write(bytes(192))
    sys.stdout.buffer.flush()
finally:
    secret[:] = bytes(len(secret))
    suffix[:] = bytes(len(suffix))
    request[:] = bytes(len(request))
'''
        path.write_text(source)
        path.chmod(0o700)
        return path

    def assert_provider_pipe_empty(self, observer, deadline):
        """Observe the retained anonymous pipe after all producer exits."""
        observer.settimeout(_remaining(deadline))
        connection, _ = observer.accept()
        descriptors = []
        unread = bytearray(97)
        try:
            with connection:
                connection.settimeout(_remaining(deadline))
                width = array.array("i").itemsize
                message, ancillary, flags, _ = connection.recvmsg(1, socket.CMSG_SPACE(width))
            for level, kind, data in ancillary:
                if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                    values = array.array("i")
                    values.frombytes(data[:len(data) - len(data) % width])
                    descriptors.extend(values)
            self.assertFalse(flags & (socket.MSG_CTRUNC | socket.MSG_TRUNC),
                             "provider_pipe_observation_truncated")
            self.assertTrue(message == b"R", "provider_pipe_observation_message")
            self.assertTrue(len(ancillary) == 1 and ancillary[0][:2] == (socket.SOL_SOCKET, socket.SCM_RIGHTS)
                            and len(ancillary[0][2]) == width and len(descriptors) == 1,
                            "provider_pipe_observation_descriptors")
            os.set_blocking(descriptors[0], False)
            self.assertTrue(os.readv(descriptors[0], [unread]) == 0,
                            "provider_sent_secret_after_rejection")
        finally:
            unread[:] = bytes(len(unread))
            for descriptor in descriptors:
                os.close(descriptor)

    @staticmethod
    def fill_pipe(descriptor):
        """Fill a real pipe, then release the temporary nonblocking mode."""
        flags = fcntl.fcntl(descriptor, fcntl.F_GETFL)
        count = 0
        try:
            fcntl.fcntl(descriptor, fcntl.F_SETFL, flags | os.O_NONBLOCK)
            for filler in (bytes(4096), b"\0"):
                while True:
                    try:
                        count += os.write(descriptor, filler)
                    except BlockingIOError:
                        break
                    if count > 1024 * 1024:
                        raise RuntimeError("provider_test_pipe_capacity")
            return count
        finally:
            fcntl.fcntl(descriptor, fcntl.F_SETFL, flags)

    def check_supply_deadlines(self, directory, record, master, request, caller_seed):
        arguments = ["--supply", "300", PROVIDER, record.path, record.record_hash,
                     record.deployment, record.snapshot_hash, record.purposes, record.caller_key]
        frame = _input(request, caller_seed, master)
        try:
            # EOF belongs to the same total budget as the bytes before it.
            # Keep the producer open, including after a complete 176B frame.
            for size in (0, 175, 176):
                read_descriptor, write_descriptor = os.pipe()
                with os.fdopen(read_descriptor, "rb", buffering=0) as source, \
                        os.fdopen(write_descriptor, "wb", buffering=0) as producer:
                    flags = fcntl.fcntl(source, fcntl.F_GETFL)
                    with memoryview(frame)[:size] as partial:
                        self.assertEqual(producer.write(partial), size)
                    started = time.monotonic()
                    refused = self.provider_command(
                        arguments, stdin_file=source, error="provider_process_timeout", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                    self.assertLess(time.monotonic() - started, 1.3, "provider_input_timeout_unbounded")
                    self.assertEqual(fcntl.fcntl(source, fcntl.F_GETFL), flags)

            # A complete real response cannot wait forever for a slow reader.
            # The held reader never drains the filler or receives a secret file.
            for nonblocking in (False, True):
                read_descriptor, write_descriptor = os.pipe()
                with os.fdopen(read_descriptor, "rb", buffering=0), \
                        os.fdopen(write_descriptor, "wb", buffering=0) as destination:
                    # Both original modes must survive borrowing, including
                    # restoration after the timeout error rather than Drop.
                    flags = fcntl.fcntl(destination, fcntl.F_GETFL)
                    if nonblocking:
                        flags |= os.O_NONBLOCK
                        fcntl.fcntl(destination, fcntl.F_SETFL, flags)
                    self.assertGreater(self.fill_pipe(destination.fileno()), 0)
                    # Filling can change additional observed status bits.
                    # The complete prepared value is the production baseline.
                    flags = fcntl.fcntl(destination, fcntl.F_GETFL)
                    self.assertEqual(bool(flags & os.O_NONBLOCK), nonblocking)
                    reached_output = False

                    def deliver_and_observe_output(process, deadline):
                        nonlocal reached_output
                        self.assertEqual(process.stdin.write(frame), len(frame))
                        process.stdin.close()
                        process.stdin = None
                        while not fcntl.fcntl(destination, fcntl.F_GETFL) & os.O_NONBLOCK:
                            if process.poll() is not None:
                                raise RuntimeError("provider_output_stage_not_reached")
                            time.sleep(min(0.001, _remaining(deadline)))
                        reached_output = True

                    output_arguments = (arguments if nonblocking else
                                        [arguments[0], "1000", *arguments[2:]])
                    started = time.monotonic()
                    refused = self.provider_command(
                        output_arguments, bytearray(frame) if nonblocking else None,
                        before_input=None if nonblocking else deliver_and_observe_output,
                        stdout_file=destination,
                        error="provider_process_timeout", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                    if not nonblocking:
                        self.assertTrue(reached_output, "provider_output_stage_not_reached")
                    self.assertLess(time.monotonic() - started, 1.3 if nonblocking else 5,
                                    "provider_output_timeout_unbounded")
                    self.assertEqual(fcntl.fcntl(destination, fcntl.F_GETFL), flags)

            # Error reporting is one best-effort write. A full diagnostic pipe
            # cannot expose its code here, but must still exit and restore flags.
            input_read, input_write = os.pipe()
            error_read, error_write = os.pipe()
            with os.fdopen(input_read, "rb", buffering=0) as source, \
                    os.fdopen(input_write, "wb", buffering=0), \
                    os.fdopen(error_read, "rb", buffering=0), \
                    os.fdopen(error_write, "wb", buffering=0) as diagnostic:
                self.assertGreater(self.fill_pipe(diagnostic.fileno()), 0)
                flags = tuple(fcntl.fcntl(stream, fcntl.F_GETFL) for stream in (source, diagnostic))
                started = time.monotonic()
                refused = self.provider_command(
                    arguments, stdin_file=source, stderr_file=diagnostic,
                    error="provider_process_timeout", strip_challenge=False,
                )
                refused[:] = bytes(len(refused))
                self.assertLess(time.monotonic() - started, 1.3, "provider_diagnostic_blocked_exit")
                self.assertEqual(tuple(fcntl.fcntl(stream, fcntl.F_GETFL)
                                       for stream in (source, diagnostic)), flags)

            # Wait for the actual input stage, then spend part of its budget
            # upstream. A stalled child must inherit the remaining time.
            faulty = self.fault_provider(directory, "stall")
            staged_arguments = [*arguments[:1], "1000", faulty, *arguments[3:]]
            read_descriptor, write_descriptor = os.pipe()
            with os.fdopen(read_descriptor, "rb", buffering=0) as source, \
                    os.fdopen(write_descriptor, "wb", buffering=0) as producer:
                flags = fcntl.fcntl(source, fcntl.F_GETFL)
                entered = None

                def deliver_late(process, deadline):
                    nonlocal entered
                    while not fcntl.fcntl(source, fcntl.F_GETFL) & os.O_NONBLOCK:
                        if process.poll() is not None:
                            raise RuntimeError("provider_supply_missing_input_stage")
                        time.sleep(min(0.001, _remaining(deadline)))
                    entered = time.monotonic()
                    time.sleep(min(0.6, _remaining(deadline)))
                    self.assertEqual(producer.write(frame), len(frame))
                    producer.close()

                refused = self.provider_command(
                    staged_arguments, stdin_file=source, before_input=deliver_late,
                    error="provider_process_timeout", strip_challenge=False,
                )
                refused[:] = bytes(len(refused))
                self.assertIsNotNone(entered)
                self.assertLess(time.monotonic() - entered, 1.45, "provider_reset_stage_deadline")
                self.assertEqual(fcntl.fcntl(source, fcntl.F_GETFL), flags)
        finally:
            frame[:] = bytes(len(frame))

    def check_backend(self, directory, state, snapshot, record, master, *, replay=None,
                      error=None, retain=False, serve=False, worker=None, port=0,
                      provider_key=None, caller_seed=CALLER_SEED, supply=False):
        self.assertFalse(serve and error is None, "provider_test_serve_requires_refusal")
        arguments = self.credentials_arguments(
            directory, state, snapshot, record.snapshot_hash, record.deployment, check=not serve,
        )
        if worker is not None:
            self.assertTrue(serve)
            arguments[-3] = str(worker)
        arguments[1:1] = ["--startup-provider", record.public_key if provider_key is None else provider_key]
        retained = None
        with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as diagnostic:
            def exchange(process):
                nonlocal retained
                deadline = time.monotonic() + 5
                provider_exchange.wait_challenge(process, output, deadline, 4096)
                capture = os.pread(output.fileno(), 4097, 0)
                lines = [line[:-1] for line in capture.splitlines(keepends=True)
                         if line.startswith(provider_exchange.REQUEST) and line.endswith(b"\n")]
                self.assertEqual(len(lines), 1)
                query = provider_exchange.request_bytes(lines[0])
                respond = self.supply if supply else self.fetch
                response = (respond(record, master, query, timeout=_remaining(deadline),
                                    caller_seed=caller_seed)
                            if replay is None else bytearray(replay))
                try:
                    if retain:
                        retained = bytearray(response)
                    process.communicate(input=response, timeout=_remaining(deadline))
                finally:
                    response[:] = bytes(len(response))

            try:
                _, code, outlived = subjects.run_process_group(
                    [str(durable.SERVER), *arguments], exchange, cwd=durable.ROOT,
                    stdin=subprocess.PIPE, stdout=output, stderr=diagnostic,
                    env={**os.environ, "EKDYS_SERVER_PORT": str(port)},
                )
                self.assertFalse(outlived)
                self.assertEqual(code, 0 if error is None else 1)
                output.seek(0)
                diagnostic.seek(0)
                captured, stderr = output.read(4097), diagnostic.read(1025)
                self.assertLessEqual(len(captured), 4096)
                self.assertLessEqual(len(stderr), 1024)
                self.assertEqual(provider_exchange.normalized(captured),
                                 credentials.PROMPT + (b"config_ok\n" if error is None else b""))
                self.assertTrue(stderr == (b"" if error is None else (error + "\n").encode("ascii")),
                                "provider_host_diagnostic_unexpected")
                return retained
            except BaseException:
                if retained is not None:
                    retained[:] = bytes(len(retained))
                raise

    def start_record_server(self, directory, configuration, state, state_hash, snapshot, record, master,
                            *, caller_seed=CALLER_SEED, supply=False):
        administrator = replace(configuration.administrator, startup_approvals=0)
        respond = self.supply if supply else self.fetch
        server = _RecordServerProcess(
            durable.SERVER, durable.WORKER, directory,
            fetch=lambda request, timeout: respond(record, master, request, timeout=timeout,
                                                   caller_seed=caller_seed),
            startup_provider_key=record.public_key, authorization_state=(state, state_hash),
            startup_credentials=(snapshot, record.snapshot_hash, record.deployment),
            bootstrap_credentials=(configuration.tokens, configuration.trusted_key, administrator),
        )
        self.addCleanup(server.close)
        return server


@unittest.skipUnless(os.name == "posix", "provider records require private POSIX files and pipes")
class ProviderRecordFlowTests(_ProviderRecordFixture):
    def test_public_argument_errors_use_one_static_diagnostic_and_help_recovers_after_full_stderr(self):
        # Keep the input producer open without a byte or EOF. Public argument
        # validation and help must finish before any secret-input read begins.
        input_read, input_write = os.pipe()
        with os.fdopen(input_read, "rb", buffering=0) as source, \
                os.fdopen(input_write, "wb", buffering=0):
            source_flags = fcntl.fcntl(source, fcntl.F_GETFL)
            for arguments in ([], ["--unknown"], ["--seal"], ["--fetch"],
                              ["--supply", "300"], ["--supply-peer", "300"],
                              ["--supply-system", "300"], ["--initialize-system", "300"],
                              ["--update-system", "300"], ["--update-snapshot"],
                              ["--replace-root"], ["--help", "extra"]):
                refused = self.provider_command(
                    arguments, stdin_file=source, error="invalid_provider_record_arguments",
                )
                refused[:] = bytes(len(refused))
                self.assertEqual(fcntl.fcntl(source, fcntl.F_GETFL), source_flags)

            def check_help():
                for flag, expected in (("--help", b"--replace-identity "),
                                       ("--help-supply", b"request112+caller_seed32+master32+EOF"),
                                       ("--help-snapshot", b"old_master32+new_master32+EOF"),
                                       ("--help-root", b"old_master32+new_master32+new_root32+EOF"),
                                       ("--help-system", b"caller_seed32+master32+EOF")):
                    help_output = self.provider_command([flag], stdin_file=source)
                    try:
                        self.assertLessEqual(len(help_output), 1024)
                        self.assertTrue(help_output.startswith(b"usage: ekdys-key-provider "))
                        self.assertIn(expected, help_output)
                    finally:
                        help_output[:] = bytes(len(help_output))

            check_help()
            for nonblocking in (False, True):
                error_read, error_write = os.pipe()
                with os.fdopen(error_read, "rb", buffering=0), \
                        os.fdopen(error_write, "wb", buffering=0) as diagnostic:
                    if nonblocking:
                        flags = fcntl.fcntl(diagnostic, fcntl.F_GETFL)
                        fcntl.fcntl(diagnostic, fcntl.F_SETFL, flags | os.O_NONBLOCK)
                    self.assertGreater(self.fill_pipe(diagnostic.fileno()), 0)
                    flags = fcntl.fcntl(diagnostic, fcntl.F_GETFL)
                    started = time.monotonic()
                    refused = self.provider_command(
                        ["--unknown"], stdin_file=source, stderr_file=diagnostic,
                        error="invalid_provider_record_arguments",
                    )
                    refused[:] = bytes(len(refused))
                    self.assertLess(time.monotonic() - started, 1.3, "provider_diagnostic_blocked_exit")
                    self.assertEqual(fcntl.fcntl(diagnostic, fcntl.F_GETFL), flags)
                    self.assertEqual(fcntl.fcntl(source, fcntl.F_GETFL), source_flags)
            refused = self.provider_command(
                ["--unknown"], stdin_file=source, error="invalid_provider_record_arguments",
            )
            refused[:] = bytes(len(refused))
            check_help()

    def test_identity_handoff_preserves_root_and_requires_new_caller_trust_and_fresh_host_approval(self):
        master, new_master, wrapping_key = (bytearray(secrets.token_bytes(32)) for _ in range(3))
        seed = bytearray.fromhex(TEST_SEED)
        new_seed, caller_seed = (bytearray(secrets.token_bytes(32)) for _ in range(2))
        try:
            public_key, caller_key = _public_key(new_seed), _public_key(caller_seed)
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-identity-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
                custody = self.credentials_directory(directory)
                records, replacements = directory / "provider", directory / "replacement-provider"
                records.mkdir(mode=0o700)
                replacements.mkdir(mode=0o700)
                deployment = secrets.token_hex(16)
                initial_snapshot = custody / "initial.enc"
                initial_hash = self.seal_credentials(
                    directory, state, initial_snapshot, deployment, configuration, state_id,
                    state_hash, wrapping_key, data_key,
                )
                initial = self.seal_record(records / "initial.enc", deployment, initial_hash,
                                           master, seed, wrapping_key)
                context = self.tls_context(directory)
                server = self.start_record_server(directory, configuration, state, state_hash,
                                                  initial_snapshot, initial, master)
                process = server.process
                self.assert_locked(server)
                self.unlock(server, state_hash, state)
                self.approve_and_start(server)
                old_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic before identity handoff", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic before identity peer", 0)

                # Pin the committed state before stopping the original Host.
                # Replacement receives two masters and a new signer, never the
                # supplied wrapping root or an unencrypted provider payload.
                snapshot = custody / "next.enc"
                snapshot_hash = self.seal_credentials(
                    directory, state, snapshot, deployment, configuration, state_id,
                    server.state_hash, wrapping_key, data_key,
                )
                source = self.seal_record(records / "next.enc", deployment, snapshot_hash,
                                          master, seed, wrapping_key)
                state_hash = server.state_hash
                left.close()
                right.close()
                server.shutdown()
                self.assert_stopped(server, process)
                protected = (self.protected_files(directory, state), self.file_state(snapshot))
                source_before = self.file_state(source.path)
                destination = replacements / "record.enc"
                arguments = ["--replace-identity", source.path, source.record_hash,
                             deployment, destination, caller_key]

                help_output = self.provider_command(["--help"])
                try:
                    self.assertLessEqual(len(help_output), 1024)
                    self.assertTrue(help_output.startswith(b"usage: ekdys-key-provider "))
                    self.assertIn(b"--replace-identity ", help_output)
                    self.assertIn(b"--help-supply ", help_output)
                finally:
                    help_output[:] = bytes(len(help_output))
                # An open pipe with no secrets proves public validation cannot
                # defer malformed arguments until the fixed input is read.
                for invalid_arguments, error in (
                    (["--unknown"], "invalid_provider_record_arguments"),
                    (arguments[:-1], "invalid_provider_record_arguments"),
                    ([*arguments[:2], "invalid", *arguments[3:]], "invalid_provider_record_hash"),
                    ([*arguments[:3], "0" * 32, *arguments[4:]], "invalid_provider_record_deployment"),
                    ([*arguments[:-1], "0" * 64], "invalid_provider_call_key"),
                ):
                    refused = self.provider_command(invalid_arguments, error=error)
                    refused[:] = bytes(len(refused))
                    self.assertFalse(destination.exists())
                for size in (95, 97):
                    frame = _input(master, new_master, new_seed)
                    if size == 95:
                        del frame[-1]
                    else:
                        frame.append(0)
                    refused = self.provider_command(arguments, frame, error="invalid_provider_record_input")
                    refused[:] = bytes(len(refused))
                    self.assertFalse(destination.exists())
                with open(os.devnull, "rb") as ordinary_input:
                    refused = self.provider_command(arguments, stdin_file=ordinary_input,
                                                    error="provider_record_input_requires_pipe")
                    refused[:] = bytes(len(refused))
                self.replace_identity_record(
                    source, destination, master, master, new_seed,
                    caller_key=caller_key, public_key=public_key, error="provider_record_key_unchanged",
                )
                self.replace_identity_record(
                    source, destination, master, new_master, seed,
                    caller_key=CALLER_KEY, public_key=source.public_key,
                    error="provider_record_identity_unchanged",
                )
                self.assertFalse(destination.exists())
                self.assertEqual(self.file_state(source.path), source_before)

                # Successful installation can precede a failed receipt. Repeat
                # exactly this independently selected replacement to confirm it;
                # the authenticated file must keep its original identity.
                read_descriptor, write_descriptor = os.pipe()
                os.close(read_descriptor)
                with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output:
                    self.replace_identity_record(
                        source, destination, master, new_master, new_seed,
                        caller_key=caller_key, public_key=public_key,
                        error="provider_record_unknown", stdout_file=broken_output,
                    )
                installed = self.file_state(destination)
                selected = self.replace_identity_record(
                    source, destination, master, new_master, new_seed,
                    caller_key=caller_key, public_key=public_key,
                )
                self.assertEqual(self.file_state(destination), installed)
                self.assertNotEqual(selected.record_hash, source.record_hash)
                self.assertNotEqual(selected.public_key, source.public_key)
                self.assertNotEqual(selected.caller_key, source.caller_key)
                third = self.seal_record(replacements / "third.enc", deployment, secrets.token_hex(32),
                                         new_master, seed, wrapping_key)
                third_before = self.file_state(third.path)
                self.replace_identity_record(
                    source, third.path, master, new_master, new_seed,
                    caller_key=caller_key, public_key=public_key, error="provider_record_exists",
                )
                self.assertEqual(self.file_state(third.path), third_before)
                self.assertEqual(self.file_state(source.path), source_before)

                # The product Rust bridge receives this controller's exact
                # selection and one request. Public validation precedes input;
                # no controller seed or master may become a command argument,
                # diagnostic, temporary file, or extra response output.
                supply_arguments = [
                    "--supply", "5000", PROVIDER, selected.path, selected.record_hash, deployment,
                    snapshot_hash, selected.purposes, caller_key,
                ]
                supply_help = self.provider_command(["--help-supply"], strip_challenge=False)
                try:
                    self.assertLessEqual(len(supply_help), 1024)
                    self.assertTrue(supply_help.startswith(b"usage: ekdys-key-provider --supply TIMEOUT_MS "))
                    self.assertIn(b"request112+caller_seed32+master32+EOF", supply_help)
                finally:
                    supply_help[:] = bytes(len(supply_help))
                for invalid_arguments, error in (
                    ([*supply_arguments[:4], "invalid", *supply_arguments[5:]],
                     "invalid_provider_record_hash"),
                    ([*supply_arguments[:5], "0" * 32, *supply_arguments[6:]],
                     "invalid_provider_record_deployment"),
                    ([*supply_arguments[:6], "0" * 64, *supply_arguments[7:]],
                     "invalid_provider_record_snapshot"),
                    ([*supply_arguments[:7], "startup,recovery", caller_key],
                     "invalid_provider_record_purposes"),
                    ([*supply_arguments[:-1], "0" * 64], "invalid_provider_call_key"),
                ):
                    refused = self.provider_command(invalid_arguments, error=error, strip_challenge=False)
                    refused[:] = bytes(len(refused))
                for invalid_timeout in ("0", "5001", "+1", "-1", "1.0", "١", " 1", ""):
                    refused = self.provider_command(
                        [supply_arguments[0], invalid_timeout, *supply_arguments[2:]],
                        error="invalid_provider_process_timeout", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                query = _request(deployment, snapshot_hash)
                for size in (175, 177):
                    frame = _input(query, caller_seed, new_master)
                    if size == 175:
                        del frame[-1]
                    else:
                        frame.append(0)
                    refused = self.provider_command(
                        supply_arguments, frame, error="invalid_provider_record_input", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                with open(os.devnull, "rb") as ordinary_input:
                    refused = self.provider_command(
                        supply_arguments, stdin_file=ordinary_input,
                        error="provider_record_input_requires_pipe", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                with tempfile.TemporaryFile() as ordinary_output:
                    # Supply no input: stdout must be rejected before waiting
                    # for any caller seed, master, request or pipe EOF.
                    refused = self.provider_command(
                        supply_arguments, stdout_file=ordinary_output,
                        error="provider_record_output_requires_pipe", strip_challenge=False,
                    )
                    refused[:] = bytes(len(refused))
                    self.assertEqual(ordinary_output.tell(), 0)
                refused = self.supply(selected, bytes(32), query, caller_seed=caller_seed,
                                      error="provider_record_key_invalid")
                refused[:] = bytes(len(refused))
                refused = self.supply(selected, new_master, query, error="provider_call_identity")
                refused[:] = bytes(len(refused))
                self.check_supply_deadlines(replacements, selected, new_master, query, caller_seed)
                # Observe the same child stdin after bridge rejection and
                # process cleanup. Only its FD crosses this private local
                # socket; the retained pipe must reach EOF without proof/key.
                for mode, error in (("nonce", "provider_process_challenge"),
                                    ("early-stderr", "provider_process_exit")):
                    deadline = time.monotonic() + 5
                    with tempfile.TemporaryDirectory(prefix="ekdys-fd-") as observation_directory:
                        observer_path = Path(observation_directory) / "s"
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as observer:
                            observer.bind(str(observer_path))
                            observer.listen(1)
                            faulty = self.fault_provider(replacements, mode, observer=observer_path)
                            refused = self.supply(
                                selected, new_master, query, caller_seed=caller_seed, provider=faulty,
                                timeout=_remaining(deadline), error=error,
                            )
                            refused[:] = bytes(len(refused))
                            self.assert_provider_pipe_empty(observer, deadline)
                # These fixtures consume the genuine proof/master only in a
                # cleared bytearray. Extra output and a private static stderr
                # diagnostic fail without returning any child diagnostic.
                for mode, error in (("overflow", "provider_process_output"),
                                    ("stderr", "provider_process_exit")):
                    faulty = self.fault_provider(replacements, mode)
                    refused = self.supply(
                        selected, new_master, query, caller_seed=caller_seed, provider=faulty, error=error,
                    )
                    refused[:] = bytes(len(refused))
                response = self.supply(selected, new_master, query, caller_seed=caller_seed)
                try:
                    self.assertTrue(memoryview(response)[64:96] == memoryview(wrapping_key),
                                    "provider_supply_changed_selected_root")
                finally:
                    response[:] = bytes(len(response))
                self.assertEqual(self.file_state(destination), installed)
                self.assertEqual(self.file_state(source.path), source_before)
                self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot)), protected)

                # A genuine proof from the old caller still cannot satisfy the
                # replacement record's encrypted ACL. New trust also rejects
                # the old signer on this Host's fresh nonce, rather than relying
                # on rejection of a previously captured response.
                refused = self.fetch(selected, new_master, _request(deployment, snapshot_hash),
                                     caller_key=CALLER_KEY, error="provider_record_caller_denied")
                refused[:] = bytes(len(refused))
                self.check_backend(directory, state, snapshot, source, master,
                                   provider_key=public_key, error="startup_provider_signature")
                self.check_backend(directory, state, snapshot, selected, new_master,
                                   caller_seed=caller_seed, supply=True)
                # Replacement publishes no global revocation. Independently
                # retaining the old record/master/caller still supplies its root.
                response = self.fetch(source, master, _request(deployment, snapshot_hash))
                try:
                    self.assertTrue(memoryview(response)[64:96] == memoryview(wrapping_key),
                                    "provider_identity_replacement_changed_source_root")
                finally:
                    response[:] = bytes(len(response))
                self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot)), protected)

                restarted = self.start_record_server(
                    directory, configuration, state, state_hash, snapshot, selected, new_master,
                    caller_seed=caller_seed, supply=True,
                )
                restarted_process = restarted.process
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_cookie_rejected(restarted.origin, context, old_cookie)
                self.approve_and_start(restarted)
                _, fresh_left = self.open_subject(owners, restarted, context, configuration.tokens[0])
                _, fresh_right = self.open_subject(owners, restarted, context, configuration.tokens[1])
                self.send_and_observe(fresh_left, fresh_right, "subject:alice", "synthetic new identity", 0)
                self.send_and_observe(fresh_right, fresh_left, "subject:bob", "synthetic new identity peer", 0)
                fresh_left.close()
                fresh_right.close()
                restarted.shutdown()
                self.assert_stopped(restarted, restarted_process)
                self.assertEqual(self.file_state(source.path), source_before)
                self.assertEqual(self.file_state(destination), installed)
                self.assertEqual(self.file_state(snapshot), protected[1])
        finally:
            for secret in (master, new_master, wrapping_key, seed, new_seed, caller_seed):
                secret[:] = bytes(len(secret))

    def test_exited_providers_and_rewrapped_master_supply_real_hosts_without_restoring_grants_or_replays(self):
        master, wrapping_key = bytearray(secrets.token_bytes(32)), bytearray(secrets.token_bytes(32))
        new_master = bytearray(secrets.token_bytes(32))
        seed = bytearray.fromhex(TEST_SEED)
        replay = None
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-host-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, initial_hash = self.fixture(directory)
                custody = self.credentials_directory(directory)
                records = directory / "provider"
                records.mkdir(mode=0o700)
                deployment = secrets.token_hex(16)
                snapshot = custody / "initial.enc"
                snapshot_hash = self.seal_credentials(
                    directory, state, snapshot, deployment, configuration, state_id,
                    initial_hash, wrapping_key, data_key,
                )
                record = self.seal_record(records / "initial.enc", deployment, snapshot_hash,
                                          master, seed, wrapping_key)
                replay = self.check_backend(directory, state, snapshot, record, master, retain=True)
                retained = (self.file_state(record.path), self.file_state(snapshot),
                            self.protected_files(directory, state))
                self.check_backend(directory, state, snapshot, record, master, replay=replay,
                                   error="startup_provider_challenge")
                self.assertEqual((self.file_state(record.path), self.file_state(snapshot),
                                  self.protected_files(directory, state)), retained)
                self.check_backend(directory, state, snapshot, record, master)

                context = self.tls_context(directory)
                server = self.start_record_server(directory, configuration, state, initial_hash,
                                                  snapshot, record, master)
                process = server.process
                self.assert_locked(server)
                self.unlock(server, initial_hash, state)
                self.approve_and_start(server)
                alice_cookie, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic provider business", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic provider peer", 0)

                # The next independent record selects the committed state. No
                # file learns a current pin or follows the old record in place.
                next_snapshot = custody / "next.enc"
                next_hash = self.seal_credentials(
                    directory, state, next_snapshot, deployment, configuration, state_id,
                    server.state_hash, wrapping_key, data_key,
                )
                next_record = self.seal_record(records / "next.enc", deployment, next_hash,
                                               master, seed, wrapping_key)
                next_state_hash = server.state_hash
                left.close()
                right.close()
                server.shutdown()
                self.assert_stopped(server, process)
                retained = (self.file_state(next_record.path), self.file_state(next_snapshot),
                            self.protected_files(directory, state))
                wrong_master = bytearray(secrets.token_bytes(32))
                try:
                    denied = self.fetch(next_record, wrong_master, _request(deployment, next_hash),
                                        error="provider_record_integrity")
                    denied[:] = bytes(len(denied))
                finally:
                    wrong_master[:] = bytes(len(wrong_master))
                self.assertEqual((self.file_state(next_record.path), self.file_state(next_snapshot),
                                  self.protected_files(directory, state)), retained)
                self.check_backend(directory, state, next_snapshot, next_record, master)

                # Rewrap in a separate process without resupplying the signing
                # seed or supplied root. The controller explicitly selects the
                # new record; the old record is neither rewritten nor retired.
                replacement = directory / "replacement-provider"
                replacement.mkdir(mode=0o700)
                rewrapped = self.rewrap_record(next_record, replacement / "record.enc", master, new_master)
                self.assertEqual((self.file_state(next_record.path), self.file_state(next_snapshot),
                                  self.protected_files(directory, state)), retained)
                self.assertNotEqual(rewrapped.record_hash, next_record.record_hash)
                for selected, supplied in ((rewrapped, master), (next_record, new_master)):
                    denied = self.fetch(selected, supplied, _request(deployment, next_hash),
                                        error="provider_record_integrity")
                    denied[:] = bytes(len(denied))
                self.check_backend(directory, state, next_snapshot, rewrapped, new_master)
                restarted = self.start_record_server(directory, configuration, state, next_state_hash,
                                                     next_snapshot, rewrapped, new_master)
                restarted_process = restarted.process
                self.assertFalse(restarted.status()["authorization_locked"])
                self.assertEqual(restarted._request("start app"), "control_rejected permission_denied")
                self.assert_cookie_rejected(restarted.origin, context, alice_cookie)
                self.approve_and_start(restarted)
                _, fresh_left = self.open_subject(owners, restarted, context, configuration.tokens[0])
                _, fresh_right = self.open_subject(owners, restarted, context, configuration.tokens[1])
                self.send_and_observe(fresh_left, fresh_right, "subject:alice", "synthetic fresh approval", 0)
                fresh_left.close()
                fresh_right.close()
                restarted.shutdown()
                self.assert_stopped(restarted, restarted_process)
        finally:
            for secret in (master, new_master, wrapping_key, seed, replay):
                if secret is not None:
                    secret[:] = bytes(len(secret))

    def test_caller_approval_binds_independent_selection_rejects_replay_and_recovers_real_hosts(self):
        master = bytearray(secrets.token_bytes(32))
        wrapping_key = bytearray(secrets.token_bytes(32))
        provider_seed = bytearray.fromhex(TEST_SEED)
        retained_proof = bytearray()
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-caller-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
                custody = self.credentials_directory(directory)
                records = directory / "provider"
                records.mkdir(mode=0o700)
                deployment = secrets.token_hex(16)
                snapshot = custody / "selected.enc"
                snapshot_hash = self.seal_credentials(
                    directory, state, snapshot, deployment, configuration, state_id,
                    state_hash, wrapping_key, data_key,
                )
                record = self.seal_record(records / "selected.enc", deployment, snapshot_hash,
                                          master, provider_seed, wrapping_key)
                unchanged = (self.file_state(record.path), self.file_state(snapshot),
                             self.protected_files(directory, state))
                query = _request(deployment, snapshot_hash)

                # The request's caller is self-declared until the authenticated
                # encrypted record checks its bound ACL. Even another valid
                # caller key and correct proof cannot replace that binding.
                refused = self.fetch(record, master, query, caller_key=provider_signing.public_key(),
                                     caller_seed=TEST_SEED, error="provider_record_caller_denied")
                refused[:] = bytes(len(refused))
                response = self.fetch(record, master, query, retain_proof=retained_proof)
                response[:] = bytes(len(response))
                self.assertEqual(len(retained_proof), 64)
                replay = self.fetch(record, master, query, proof=retained_proof, send_master=False,
                                    error="provider_call_signature")
                replay[:] = bytes(len(replay))

                # Independent signer policy comes from this controller's
                # retained selection, never from values copied out of a new
                # challenge. No authorization means EOF without any master.
                wrong_record_hash = (int(record.record_hash, 16) ^ 1).to_bytes(32, "big").hex()
                other_snapshot = (int(snapshot_hash, 16) ^ 1).to_bytes(32, "big").hex()
                wrong_deployment = (int(deployment, 16) ^ 1).to_bytes(16, "big").hex()
                for selected, requested, signer_seed, expected in (
                    (replace(record, record_hash=wrong_record_hash), query, CALLER_SEED,
                     "provider_call_selection"),
                    (replace(record, deployment=wrong_deployment), query, CALLER_SEED,
                     "provider_call_selection"),
                    (record, _request(deployment, other_snapshot), CALLER_SEED,
                     "provider_call_selection"),
                    (record, _request(deployment, snapshot_hash, purpose=2), CALLER_SEED,
                     "provider_call_selection"),
                    (record, query, TEST_SEED, "provider_call_identity"),
                ):
                    def refuse(challenge, remaining, selected=selected, signer_seed=signer_seed,
                               expected=expected):
                        denied = self.authorize(selected, challenge, error=expected,
                                                seed=signer_seed, timeout=remaining)
                        self.assertFalse(denied)
                        return None

                    denied = self.provider_command(
                        ["--fetch", record.path, record.record_hash, deployment, CALLER_KEY],
                        bytearray(requested), error="invalid_provider_record_input", challenge=refuse,
                    )
                    denied[:] = bytes(len(denied))
                    self.assertEqual((self.file_state(record.path), self.file_state(snapshot),
                                      self.protected_files(directory, state)), unchanged)

                # A queued secret after an invalid proof remains unread. Keep
                # the writer open and inspect the same anonymous pipe only
                # after the child has exited and its endpoints are reclaimed.
                queued = _input(query, bytes(64), master)
                unread = bytearray(33)
                try:
                    with ExitStack() as pipe_owners:
                        read_descriptor, write_descriptor = os.pipe()
                        pipe_owners.callback(os.close, write_descriptor)
                        source = pipe_owners.enter_context(os.fdopen(read_descriptor, "rb", buffering=0))
                        observer = os.dup(source.fileno())
                        pipe_owners.callback(os.close, observer)
                        self.assertEqual(os.write(write_descriptor, queued), len(queued))
                        denied = self.provider_command(
                            ["--fetch", record.path, record.record_hash, deployment, CALLER_KEY],
                            error="provider_call_signature", stdin_file=source,
                        )
                        denied[:] = bytes(len(denied))
                        os.set_blocking(observer, False)
                        amount = os.readv(observer, [unread])
                        self.assertEqual(amount, 32)
                        self.assertTrue(memoryview(unread)[:amount] == memoryview(master),
                                        "provider_call_consumed_master_before_proof")
                finally:
                    queued[:] = bytes(len(queued))
                    unread[:] = bytes(len(unread))
                self.assertEqual((self.file_state(record.path), self.file_state(snapshot),
                                  self.protected_files(directory, state)), unchanged)

                # Fresh caller approval supplies only the wrapping root. It
                # cannot restore saved grants or replace administrator proof.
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
                self.send_and_observe(left, right, "subject:alice", "synthetic caller approval", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic caller peer", 0)
                left.close()
                right.close()
                server.shutdown()
                self.assert_stopped(server, process)
        finally:
            for secret in (master, wrapping_key, provider_seed, retained_proof):
                secret[:] = bytes(len(secret))

    def test_wrong_record_deployment_purpose_and_snapshot_refuse_without_mutating_the_selected_record(self):
        master, root = bytearray(secrets.token_bytes(32)), bytearray(secrets.token_bytes(32))
        seed = bytearray.fromhex(TEST_SEED)
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-selection-") as temporary:
                directory = Path(temporary)
                deployment, snapshot_hash = secrets.token_hex(16), secrets.token_hex(32)
                record = self.seal_record(directory / "record.enc", deployment, snapshot_hash, master, seed, root)
                retained = self.file_state(record.path)
                wrong_hash = ((int(record.record_hash, 16) ^ 1)).to_bytes(32, "big").hex()
                other_deployment = ((int(deployment, 16) ^ 1) or 2).to_bytes(16, "big").hex()
                other_snapshot = (int(snapshot_hash, 16) ^ 1).to_bytes(32, "big").hex()
                cases = [
                    (replace(record, record_hash=wrong_hash), _request(deployment, snapshot_hash),
                     "provider_record_mismatch"),
                    (replace(record, deployment=other_deployment), _request(other_deployment, snapshot_hash),
                     "provider_record_integrity"),
                    (record, _request(deployment, snapshot_hash, purpose=2), "provider_record_request"),
                    (record, _request(deployment, other_snapshot), "provider_record_request"),
                ]
                for selected, query, error in cases:
                    with self.subTest(refusal=error):
                        denied = self.fetch(selected, master, query, error=error,
                                            unrestricted_test_signer=True)
                        denied[:] = bytes(len(denied))
                        self.assertEqual(self.file_state(record.path), retained)
                response = self.fetch(record, master, _request(deployment, snapshot_hash))
                try:
                    self.assertTrue(memoryview(response)[64:96] == memoryview(root),
                                    "provider_record_did_not_supply_selected_root")
                finally:
                    response[:] = bytes(len(response))
                self.assertEqual(self.file_state(record.path), retained)
        finally:
            for secret in (master, root, seed):
                secret[:] = bytes(len(secret))

    def test_rootless_refusal_records_preserve_policy_through_rewrap_and_ready_requires_fresh_host_approval(self):
        master, new_master, wrapping_key = (bytearray(secrets.token_bytes(32)) for _ in range(3))
        seed = bytearray.fromhex(TEST_SEED)
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-refusal-") as temporary, ExitStack() as owners:
                directory = Path(temporary)
                configuration, data_key, _, state_id, state, state_hash = self.fixture(directory)
                snapshot = self.credentials_directory(directory) / "selected.enc"
                records, replacements = directory / "provider", directory / "rewrapped-provider"
                records.mkdir(mode=0o700)
                replacements.mkdir(mode=0o700)
                deployment = secrets.token_hex(16)
                snapshot_hash = self.seal_credentials(
                    directory, state, snapshot, deployment, configuration, state_id,
                    state_hash, wrapping_key, data_key,
                )
                protected = (self.protected_files(directory, state), self.file_state(snapshot))
                # Reserve only an IPv4 loopback port. A premature server bind
                # would replace the expected provider refusal with a bind error.
                reserved = owners.enter_context(socket.socket(socket.AF_INET, socket.SOCK_STREAM))
                reserved.bind(("127.0.0.1", 0))
                worker = directory / "unexpected-worker"
                worker.write_text('#!/bin/sh\nprintf invoked > "$0.invoked"\nexit 91\n')
                worker.chmod(0o700)
                marker = worker.with_name(worker.name + ".invoked")
                query = _request(deployment, snapshot_hash)

                for status, code in (("locked", 2), ("missing", 3), ("unavailable", 4)):
                    with self.subTest(status=status):
                        path = records / (status + ".enc")
                        if status == "locked":
                            arguments = ["--seal-refusal", path, deployment, snapshot_hash,
                                         "startup", CALLER_KEY, status]
                            refused = self.provider_command(
                                [*arguments[:-1], "ready"], error="invalid_provider_record_status",
                            )
                            refused[:] = bytes(len(refused))
                            for size in (63, 65):
                                frame = _input(master, seed)
                                if size == 63:
                                    del frame[-1]
                                else:
                                    frame.append(0)
                                refused = self.provider_command(
                                    arguments, frame, error="invalid_provider_record_input",
                                )
                                refused[:] = bytes(len(refused))
                                self.assertFalse(path.exists())
                            with open(os.devnull, "rb") as ordinary_input:
                                refused = self.provider_command(
                                    arguments, stdin_file=ordinary_input,
                                    error="provider_record_input_requires_pipe",
                                )
                                refused[:] = bytes(len(refused))
                            self.assertFalse(path.exists())
                            read_descriptor, write_descriptor = os.pipe()
                            os.close(read_descriptor)
                            with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output:
                                self.seal_refusal(path, deployment, snapshot_hash, master, seed, status,
                                                  error="provider_record_unknown", stdout_file=broken_output)
                            installed = self.file_state(path)
                        record = self.seal_refusal(path, deployment, snapshot_hash, master, seed, status)
                        original = self.file_state(path)
                        if status == "locked":
                            self.assertEqual(original, installed)
                            self.seal_refusal(path, deployment, snapshot_hash, master, seed, "missing",
                                              error="provider_record_exists")
                            self.seal_record(path, deployment, snapshot_hash, master, seed, wrapping_key,
                                             error="provider_record_exists")
                            self.assertEqual(self.file_state(path), original)

                        destination = replacements / (status + ".enc")
                        if status == "locked":
                            read_descriptor, write_descriptor = os.pipe()
                            os.close(read_descriptor)
                            with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output:
                                self.rewrap_record(record, destination, master, new_master,
                                                   error="provider_record_unknown", stdout_file=broken_output)
                            rewrapped_identity = self.file_state(destination)
                        rewrapped = self.rewrap_record(record, destination, master, new_master)
                        rewrapped_before = self.file_state(destination)
                        if status == "locked":
                            self.assertEqual(rewrapped_before, rewrapped_identity)
                            third = self.seal_refusal(replacements / "third.enc", deployment, snapshot_hash,
                                                      new_master, seed, "missing")
                            third_before = self.file_state(third.path)
                            self.rewrap_record(record, third.path, master, new_master,
                                               error="provider_record_exists")
                            self.assertEqual(self.file_state(third.path), third_before)
                        for selected, supplied_master in ((record, master), (rewrapped, new_master)):
                            response = self.fetch(selected, supplied_master, query)
                            try:
                                self.assertEqual(response[8:10], bytes((1, code)))
                                self.assertFalse(any(memoryview(response)[10:16]),
                                                 "provider_refusal_reserved_bytes")
                                self.assertFalse(any(memoryview(response)[32:96]),
                                                 "provider_refusal_disclosed_pin_or_root")
                            finally:
                                response[:] = bytes(len(response))
                        self.check_backend(directory, state, snapshot, record, master,
                                           error="startup_provider_" + status)
                        self.check_backend(
                            directory, state, snapshot, rewrapped, new_master,
                            error="startup_provider_" + status, serve=True, worker=worker,
                            port=reserved.getsockname()[1],
                        )
                        self.assertFalse(marker.exists(), "refused_provider_started_worker")

                        if status == "locked":
                            def wrong_caller(challenge, remaining):
                                refused = self.authorize(record, challenge, timeout=remaining,
                                                         error="provider_call_identity")
                                refused[:] = bytes(len(refused))
                                return None

                            refused = self.provider_command(
                                ["--fetch", path, record.record_hash, deployment, provider_signing.public_key()],
                                bytearray(query), challenge=wrong_caller, error="invalid_provider_record_input",
                            )
                            refused[:] = bytes(len(refused))
                            refused = self.fetch(record, master, query, proof=bytes(64), send_master=False,
                                                 error="provider_call_signature")
                            refused[:] = bytes(len(refused))
                            wrong_pin = (int(snapshot_hash, 16) ^ 1).to_bytes(32, "big").hex()
                            for requested in (_request(deployment, wrong_pin),
                                              _request(deployment, snapshot_hash, purpose=2)):
                                refused = self.fetch(record, master, requested, error="provider_record_request",
                                                     unrestricted_test_signer=True)
                                refused[:] = bytes(len(refused))
                            with tempfile.TemporaryFile() as ordinary_output:
                                refused = self.provider_command(
                                    ["--fetch", path, record.record_hash, deployment, CALLER_KEY],
                                    stdout_file=ordinary_output, error="provider_record_output_requires_pipe",
                                )
                                refused[:] = bytes(len(refused))
                                self.assertEqual(ordinary_output.tell(), 0)
                        if status == "missing":
                            # A Missing policy needs a real authenticated record.
                            # Missing files, absent masters and bad masters are
                            # static failures, never a forged signed Missing.
                            absent = replace(record, path=records / "absent.enc")
                            for selected, supplied_master, send_master, error in (
                                (absent, master, True, "provider_record_unavailable"),
                                (record, new_master, True, "provider_record_integrity"),
                                (record, master, False, "invalid_provider_record_input"),
                            ):
                                refused = self.fetch(selected, supplied_master, query,
                                                     send_master=send_master, error=error)
                                refused[:] = bytes(len(refused))
                            self.assertFalse(absent.path.exists())
                        self.assertEqual(self.file_state(path), original)
                        self.assertEqual(self.file_state(destination), rewrapped_before)
                        self.assertEqual((self.protected_files(directory, state), self.file_state(snapshot)),
                                         protected)

                # A distinct, independently selected Ready record supplies the
                # root only now. Host proof, unlock and new consent still apply.
                ready = self.seal_record(records / "ready.enc", deployment, snapshot_hash,
                                         master, seed, wrapping_key)
                self.check_backend(directory, state, snapshot, ready, master)
                server = self.start_record_server(directory, configuration, state, state_hash,
                                                  snapshot, ready, master)
                process = server.process
                self.assert_locked(server)
                self.unlock(server, state_hash, state)
                self.approve_and_start(server)
                context = self.tls_context(directory)
                _, left = self.open_subject(owners, server, context, configuration.tokens[0])
                _, right = self.open_subject(owners, server, context, configuration.tokens[1])
                self.send_and_observe(left, right, "subject:alice", "synthetic ready after refusal", 0)
                self.send_and_observe(right, left, "subject:bob", "synthetic ready peer after refusal", 0)
                left.close()
                right.close()
                server.shutdown()
                self.assert_stopped(server, process)
                self.assertEqual(self.file_state(snapshot), protected[1])
        finally:
            for secret in (master, new_master, wrapping_key, seed):
                secret[:] = bytes(len(secret))

    def test_public_validation_exact_frames_and_lost_seal_receipt_preserve_explicit_confirmation(self):
        master, root = bytearray(secrets.token_bytes(32)), bytearray(secrets.token_bytes(32))
        seed = bytearray.fromhex(TEST_SEED)
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-frames-") as temporary:
                directory = Path(temporary)
                deployment, snapshot_hash = secrets.token_hex(16), secrets.token_hex(32)
                path = directory / "record.enc"
                seal = ["--seal", path, deployment, snapshot_hash, "startup", CALLER_KEY]
                help_output = self.provider_command(["--help"])
                try:
                    self.assertLessEqual(len(help_output), 1024)
                    self.assertTrue(help_output.startswith(b"usage: ekdys-key-provider "))
                finally:
                    help_output[:] = bytes(len(help_output))
                public_cases = [
                    (["--unknown"], "invalid_provider_record_arguments"),
                    (seal[:-1], "invalid_provider_record_arguments"),
                    ([*seal[:4], "startup,recovery", CALLER_KEY], "invalid_provider_record_purposes"),
                    ([*seal[:4], "startup,startup", CALLER_KEY], "invalid_provider_record_purposes"),
                    (["--seal", path, "0" * 32, snapshot_hash, "startup", CALLER_KEY],
                     "invalid_provider_record_deployment"),
                    ([*seal[:-1], "0" * 64], "invalid_provider_call_key"),
                    (["--fetch", path, "invalid", deployment, CALLER_KEY], "invalid_provider_record_hash"),
                    (["--fetch", path, "1" * 64, deployment, "0" * 64], "invalid_provider_call_key"),
                ]
                for arguments, error in public_cases:
                    refused = self.provider_command(arguments, error=error)
                    refused[:] = bytes(len(refused))
                    self.assertFalse(path.exists())
                for size in (95, 97):
                    frame = _input(master, seed, root)
                    if size == 95:
                        del frame[-1]
                    else:
                        frame.append(0)
                    refused = self.provider_command(seal, frame, error="invalid_provider_record_input")
                    refused[:] = bytes(len(refused))
                    self.assertFalse(path.exists())
                with open(os.devnull, "rb") as ordinary_input:
                    refused = self.provider_command(seal, error="provider_record_input_requires_pipe",
                                                    stdin_file=ordinary_input)
                    refused[:] = bytes(len(refused))
                self.assertFalse(path.exists())

                read_descriptor, write_descriptor = os.pipe()
                os.close(read_descriptor)
                with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output:
                    self.seal_record(path, deployment, snapshot_hash, master, seed, root,
                                     error="provider_record_unknown", stdout_file=broken_output)
                installed = self.file_state(path)
                record = self.seal_record(path, deployment, snapshot_hash, master, seed, root)
                self.assertEqual(self.file_state(path), installed)
                fetch = ["--fetch", path, record.record_hash, deployment, CALLER_KEY]
                # A short public request cannot reach authorization. A complete
                # request followed by truncated proof still refuses after only
                # a public challenge, without decrypting or returning a root.
                for frame in (bytearray(_request(deployment, snapshot_hash)[:-1]),
                              _input(_request(deployment, snapshot_hash), bytes(63))):
                    refused = self.provider_command(fetch, frame, error="invalid_provider_record_input")
                    refused[:] = bytes(len(refused))
                    self.assertEqual(self.file_state(path), installed)
                with open(os.devnull, "rb") as ordinary_input:
                    refused = self.provider_command(fetch, error="provider_record_input_requires_pipe",
                                                    stdin_file=ordinary_input)
                    refused[:] = bytes(len(refused))
                with tempfile.TemporaryFile() as ordinary_output:
                    # No input or EOF is supplied: rejecting this output must
                    # precede any secret read. The file can never receive root.
                    refused = self.provider_command(fetch, error="provider_record_output_requires_pipe",
                                                    stdout_file=ordinary_output)
                    refused[:] = bytes(len(refused))
                    self.assertEqual(ordinary_output.tell(), 0)
                authorize = ["--authorize", record.record_hash, deployment, snapshot_hash, "startup"]
                with open(os.devnull, "rb") as ordinary_input:
                    refused = self.provider_command(authorize, error="provider_record_input_requires_pipe",
                                                    stdin_file=ordinary_input)
                    refused[:] = bytes(len(refused))
                with tempfile.TemporaryFile() as ordinary_output:
                    refused = self.provider_command(authorize, error="provider_record_output_requires_pipe",
                                                    stdout_file=ordinary_output)
                    refused[:] = bytes(len(refused))
                    self.assertEqual(ordinary_output.tell(), 0)

                def check_authorizer(challenge, remaining):
                    deadline = time.monotonic() + remaining
                    caller_seed = bytearray.fromhex(CALLER_SEED)
                    try:
                        for size in (271, 273):
                            frame = _input(caller_seed, challenge)
                            if size == 271:
                                del frame[-1]
                            else:
                                frame.append(0)
                            refused = self.provider_command(
                                authorize, frame, error="invalid_provider_record_input",
                                timeout=_remaining(deadline),
                            )
                            refused[:] = bytes(len(refused))
                        for offset in (0, 8, 64, 72):
                            malformed = bytearray(challenge)
                            malformed[offset] ^= 0xff
                            refused = self.authorize(
                                record, malformed, error="invalid_provider_call_challenge",
                                timeout=_remaining(deadline),
                            )
                            refused[:] = bytes(len(refused))
                        no_nonce = bytearray(challenge)
                        no_nonce[176:208] = bytes(32)
                        refused = self.authorize(record, no_nonce, error="provider_call_selection",
                                                 timeout=_remaining(deadline))
                        refused[:] = bytes(len(refused))
                        refused = self.authorize(record, challenge, error="invalid_provider_call_key",
                                                 timeout=_remaining(deadline), seed="0" * 64)
                        refused[:] = bytes(len(refused))
                        proof = self.authorize(record, challenge, timeout=_remaining(deadline))
                        try:
                            return _input(proof, master)
                        finally:
                            proof[:] = bytes(len(proof))
                    finally:
                        caller_seed[:] = bytes(len(caller_seed))

                response = self.provider_command(fetch, bytearray(_request(deployment, snapshot_hash)),
                                                 challenge=check_authorizer)
                try:
                    self.assertEqual(len(response), 192)
                    self.assertTrue(memoryview(response)[64:96] == memoryview(root),
                                    "provider_record_did_not_supply_selected_root")
                finally:
                    response[:] = bytes(len(response))
                for size in (31, 33):
                    def malformed_master(challenge, remaining, size=size):
                        proof = self.authorize(record, challenge, timeout=remaining)
                        try:
                            frame = _input(proof, master)
                        finally:
                            proof[:] = bytes(len(proof))
                        if size == 31:
                            del frame[-1]
                        else:
                            frame.append(0)
                        return frame

                    refused = self.provider_command(
                        fetch, bytearray(_request(deployment, snapshot_hash)),
                        challenge=malformed_master, error="invalid_provider_record_input",
                    )
                    refused[:] = bytes(len(refused))
                    self.assertEqual(self.file_state(path), installed)
                self.assertEqual(self.file_state(path), installed)
                response = self.fetch(record, master, _request(deployment, snapshot_hash))
                response[:] = bytes(len(response))
                self.assertEqual(self.file_state(path), installed)
        finally:
            for secret in (master, root, seed):
                secret[:] = bytes(len(secret))

    def test_rewrap_exact_input_refusals_and_lost_receipt_preserve_explicit_selection_and_purposes(self):
        master, new_master, root = (bytearray(secrets.token_bytes(32)) for _ in range(3))
        seed = bytearray.fromhex(TEST_SEED)
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-provider-rewrap-") as temporary:
                directory = Path(temporary)
                source_directory, destination_directory = directory / "source", directory / "destination"
                source_directory.mkdir(mode=0o700)
                destination_directory.mkdir(mode=0o700)
                deployment, snapshot_hash = secrets.token_hex(16), secrets.token_hex(32)
                source = self.seal_record(source_directory / "record.enc", deployment, snapshot_hash,
                                          master, seed, root,
                                          purposes="startup,storage,state-recovery,maintenance")
                retained_source = self.file_state(source.path)
                destination = destination_directory / "record.enc"
                arguments = ["--rewrap", source.path, source.record_hash, deployment, destination]
                # Leave the pipe open and supply no secrets: public validation
                # must finish before it could wait for an input frame or EOF.
                for invalid_arguments, error in (
                    (["--rewrap", source.path, "invalid", deployment, destination],
                     "invalid_provider_record_hash"),
                    (["--rewrap", source.path, source.record_hash, "0" * 32, destination],
                     "invalid_provider_record_deployment"),
                ):
                    denied = self.provider_command(invalid_arguments, error=error)
                    denied[:] = bytes(len(denied))
                    self.assertFalse(destination.exists())
                with open(os.devnull, "rb") as ordinary_input:
                    denied = self.provider_command(arguments, stdin_file=ordinary_input,
                                                   error="provider_record_input_requires_pipe")
                    denied[:] = bytes(len(denied))
                for size in (63, 65):
                    frame = _input(master, new_master)
                    if size == 63:
                        del frame[-1]
                    else:
                        frame.append(0)
                    denied = self.provider_command(arguments, frame, error="invalid_provider_record_input")
                    denied[:] = bytes(len(denied))
                    self.assertFalse(destination.exists())
                for old_key, replacement_key, error in (
                    (master, master, "provider_record_key_unchanged"),
                    (master, bytes(32), "provider_record_key_invalid"),
                    (master, seed, "provider_record_key_reuse"),
                    (master, root, "provider_record_key_reuse"),
                    (new_master, master, "provider_record_integrity"),
                ):
                    with self.subTest(refusal=error):
                        self.rewrap_record(source, destination, old_key, replacement_key, error=error)
                        self.assertEqual(self.file_state(source.path), retained_source)
                        self.assertFalse(destination.exists())

                # The installation can succeed before stdout fails. Confirm the
                # same payload explicitly; never overwrite it with another seal.
                read_descriptor, write_descriptor = os.pipe()
                os.close(read_descriptor)
                with os.fdopen(write_descriptor, "wb", buffering=0) as broken_output:
                    self.rewrap_record(source, destination, master, new_master,
                                       error="provider_record_unknown", stdout_file=broken_output)
                installed = self.file_state(destination)
                selected = self.rewrap_record(source, destination, master, new_master)
                self.assertEqual(self.file_state(destination), installed)
                self.assertEqual(self.file_state(source.path), retained_source)
                self.assertNotEqual(selected.record_hash, source.record_hash)
                for record, supplied_master in ((selected, new_master), (source, master)):
                    for purpose in (1, 2, 3, 4):
                        response = self.fetch(record, supplied_master,
                                              _request(deployment, snapshot_hash, purpose=purpose))
                        try:
                            self.assertTrue(memoryview(response)[64:96] == memoryview(root),
                                            "provider_record_rewrap_changed_root")
                        finally:
                            response[:] = bytes(len(response))
                    denied = self.fetch(record, supplied_master,
                                        _request(deployment, snapshot_hash, purpose=5),
                                        error="provider_record_request", unrestricted_test_signer=True)
                    denied[:] = bytes(len(denied))
                for record, wrong_master in ((selected, master), (source, new_master)):
                    denied = self.fetch(record, wrong_master, _request(deployment, snapshot_hash),
                                        error="provider_record_integrity")
                    denied[:] = bytes(len(denied))

                # A valid but different target is authenticated and preserved.
                third = self.seal_record(destination_directory / "third.enc", deployment,
                                         secrets.token_hex(32), new_master, seed, root)
                retained_third = self.file_state(third.path)
                self.rewrap_record(source, third.path, master, new_master, error="provider_record_exists")
                self.assertEqual(self.file_state(third.path), retained_third)
                self.assertEqual(self.file_state(source.path), retained_source)

                recovery = self.seal_record(source_directory / "recovery.enc", deployment, snapshot_hash,
                                            master, seed, root, purposes="recovery")
                selected_recovery = self.rewrap_record(
                    recovery, destination_directory / "recovery.enc", master, new_master,
                )
                denied = self.fetch(selected_recovery, new_master, _request(deployment, snapshot_hash),
                                    error="provider_record_request", unrestricted_test_signer=True)
                denied[:] = bytes(len(denied))
                response = self.fetch(selected_recovery, new_master,
                                      _request(deployment, snapshot_hash, purpose=5))
                try:
                    self.assertTrue(memoryview(response)[64:96] == memoryview(root),
                                    "provider_record_rewrap_changed_recovery_root")
                finally:
                    response[:] = bytes(len(response))
                self.assertEqual(self.file_state(destination), installed)
                self.assertEqual(self.file_state(source.path), retained_source)
        finally:
            for secret in (master, new_master, root, seed):
                secret[:] = bytes(len(secret))
