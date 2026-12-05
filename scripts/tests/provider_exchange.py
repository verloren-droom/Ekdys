"""Test-only signed provider exchange through the existing bounded child owner."""
import os
import subprocess
import time

from scripts.tests import provider_signing


REQUEST = b"startup_provider_request "
DOMAIN = b"ekdys-startup-provider-response\0"
_PROTECTED_MODES = {
    "--rewrap-startup-credentials", "--update-startup-expectations", "--update-startup-storage",
    "--publish-startup-storage", "--prepare-startup-recovery", "--recover-startup-credentials",
    "--retire-startup-snapshot", "--rewrap-startup-recovery",
}


def arguments(selected):
    selected = list(selected)
    if selected and "--startup-provider" not in selected and (
            "--startup-credentials" in selected or selected[0] in _PROTECTED_MODES):
        selected[1:1] = ["--startup-provider", provider_signing.public_key()]
    return selected


def request_bytes(line):
    """Parse one complete public request from the bounded line reader."""
    if isinstance(line, str):
        try:
            line = line.encode("ascii")
        except UnicodeEncodeError:
            raise RuntimeError("provider_fixture_request") from None
    if (not line.startswith(REQUEST) or len(line) != len(REQUEST) + 224
            or any(value not in b"0123456789abcdef" for value in line[len(REQUEST):])):
        raise RuntimeError("provider_fixture_request")
    request = bytes.fromhex(line[len(REQUEST):].decode("ascii"))
    if request[:8] != b"EKDYSREQ" or not 1 <= request[8] <= 5 or request[9:16] != bytes(7):
        raise RuntimeError("provider_fixture_request")
    return request


def challenge(line):
    return request_bytes(line)[80:112]


def captured_challenge(output):
    found = []
    for line in output.splitlines(keepends=True):
        if line.startswith(REQUEST):
            if not line.endswith(b"\n"):
                continue
            found.append(challenge(line[:-1]))
    if len(found) > 1:
        raise RuntimeError("provider_fixture_duplicate_challenge")
    return found[0] if found else None


def normalized(output):
    # Preserve the original full capture in the command owner. Only a complete,
    # strictly parsed public challenge line is omitted from legacy assertions.
    captured_challenge(output)
    retained = []
    for line in output.splitlines(keepends=True):
        if line.startswith(REQUEST):
            if not line.endswith(b"\n"):
                raise RuntimeError("provider_fixture_incomplete_challenge")
            challenge(line[:-1])
        else:
            retained.append(line)
    return b"".join(retained)


def bind(request, nonce):
    if callable(request):
        return bytearray(request(nonce))
    response = bytearray(request)
    try:
        if response.startswith(b"EKDYSKEY") and len(response) >= 192:
            response[96:128] = nonce
            message = bytearray(160)
            try:
                message[:32] = DOMAIN
                message[32:] = memoryview(response)[:128]
                response[128:192] = provider_signing.sign(message)
            finally:
                message[:] = bytes(len(message))
        return response
    except BaseException:
        response[:] = bytes(len(response))
        raise


def wait_challenge(process, output, deadline, output_limit):
    while True:
        captured = os.pread(output.fileno(), output_limit + 1, 0)
        if len(captured) > output_limit:
            raise RuntimeError("provider_fixture_output_limit")
        nonce = captured_challenge(captured)
        if nonce is not None or process.poll() is not None:
            return nonce
        if time.monotonic() >= deadline:
            raise subprocess.TimeoutExpired(process.args, 5)
        time.sleep(0.001)


def communicate(process, request, output, *, protected, output_limit, timeout=5):
    deadline = time.monotonic() + timeout
    response = None
    try:
        nonce = wait_challenge(process, output, deadline, output_limit) if protected else None
        if nonce is not None:
            response = bind(request, nonce)
        else:
            response = bytearray() if callable(request) else bytearray(request)
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise subprocess.TimeoutExpired(process.args, timeout)
        process.communicate(input=response, timeout=remaining)
    finally:
        if response is not None:
            response[:] = bytes(len(response))
