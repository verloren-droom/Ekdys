"""Owned synthetic server fixtures for certificate-validated private IPv4 tests.

These helpers provision reference credentials; they grant no installed-client or
formal account qualification and expose no browser UI or browser driver.
"""
from dataclasses import dataclass, field
from pathlib import Path
import hashlib
import ipaddress
import json
import os
import queue
import secrets
import selectors
import signal
import socket
import subprocess
import tempfile
import threading
import time

from scripts import ROOT
from scripts.ekdys_tools.execution_metrics import MAX_CONTROL_LINE_BYTES, parse_executions
from scripts.ekdys_tools.plugin_archive import MANIFEST_BYTES, SCRIPT_ENTRIES, SOURCE_BYTES, package_sha256, read_file
from scripts.ekdys_tools.processes import run_process_group

REFERENCE_APPLICATION_PACKAGE = ROOT / "tests/fixtures/plugins/chat-ts"
REFERENCE_EXTENSION_PACKAGE = ROOT / "tests/fixtures/plugins/autoreply-ts"
OPENSSL_EC_REQUEST = (
    "-config", ROOT / "tests/fixtures/tls/openssl.cnf", "-newkey", "ec",
    "-pkeyopt", "ec_paramgen_curve:prime256v1", "-pkeyopt", "ec_param_enc:named_curve", "-nodes",
)
MAX_BOOTSTRAP_PAYLOAD_BYTES = 4096
RFC1918_NETWORKS = tuple(map(ipaddress.IPv4Network, ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))


def default_lan_address():
    """Use an explicitly selected private interface or the default route source."""
    try:
        if "EKDYS_TEST_LAN_IPV4" in os.environ:
            address = ipaddress.IPv4Address(os.environ["EKDYS_TEST_LAN_IPV4"])
        else:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as route:
                route.connect(("1.1.1.1", 9))
                address = ipaddress.IPv4Address(route.getsockname()[0])
    except (OSError, ValueError):
        raise RuntimeError("server_lan_address_unavailable") from None
    if not any(address in network for network in RFC1918_NETWORKS):
        raise RuntimeError("server_lan_address_unavailable")
    return address


def cleanup_process_group(process):
    """Stop and reap our process group, including descendant processes."""
    def signal_group(sig):
        try:
            os.killpg(process.pid, sig)
        except ProcessLookupError:
            pass
        except PermissionError:
            # Darwin can return EPERM for an already emptied process group.
            # Accept only a reaped direct process and no surviving members.
            if process.poll() is None:
                raise
            groups = subprocess.check_output(["ps", "-axo", "pgid="], text=True, timeout=3)
            if str(process.pid) in groups.split():
                raise
    for sig in (signal.SIGTERM, signal.SIGKILL):
        signal_group(sig)
        try:
            process.wait(timeout=5)
            # Reap the direct process, but still kill any orphaned group members.
            signal_group(signal.SIGKILL)
            return
        except subprocess.TimeoutExpired:
            continue
    raise RuntimeError("test_process_cleanup_failed")


def certificates(directory, bind_address=None):
    """Create disposable CA/leaf files valid for the selected private address."""
    config = directory / "server.ext"
    alternative = "DNS:localhost"
    if bind_address is not None:
        address = ipaddress.IPv4Address(bind_address)
        if not any(address in network for network in RFC1918_NETWORKS):
            raise RuntimeError("server_lan_address_invalid")
        alternative = f"IP:{address}"
    config.write_text(f"subjectAltName={alternative}\nextendedKeyUsage=serverAuth\n"
                      "keyUsage=critical,digitalSignature\nbasicConstraints=critical,CA:FALSE\n"
                      "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n")
    (directory / "index.txt").write_text("")
    (directory / "serial").write_text("02\n")
    (directory / "crlnumber").write_text("01\n")
    (directory / "ca.conf").write_text(
        "[ca]\ndefault_ca=temporary\n[temporary]\ndatabase=index.txt\nserial=serial\ncrlnumber=crlnumber\n"
        "new_certs_dir=.\nprivate_key=ca.key\ncertificate=ca.pem\ndefault_md=sha256\n"
        "policy=subject\n[subject]\ncommonName=supplied\n")
    commands = [
        ["req", "-x509", *OPENSSL_EC_REQUEST,
         "-keyout", "ca.key", "-out", "ca.pem", "-days", "1", "-subj", "/CN=Ekdys temporary test CA",
         "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
         "-addext", "subjectKeyIdentifier=hash"],
        ["req", "-new", *OPENSSL_EC_REQUEST,
         "-keyout", "server.key", "-out", "server.csr", "-subj", "/CN=localhost"],
        ["x509", "-req", "-sha256", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
         "-CAcreateserial", "-out", "server.pem", "-days", "1", "-extfile", "server.ext"],
        ["ca", "-batch", "-notext", "-config", "ca.conf", "-in", "server.csr", "-out", "expired.pem",
         "-startdate", "20200101000000Z", "-enddate", "20200102000000Z", "-extfile", "server.ext"],
    ]
    for command in commands:
        subprocess.run(["openssl", *command], cwd=directory, check=True, timeout=10,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for path in directory.iterdir():
        path.chmod(0o600)


def write_lan_startup_config(directory, worker, packages, trusted_key, configuration_hash,
                             address, *, storage=None):
    """Bind the test endpoint to the same private interface used by its only allowed source."""
    application, *extensions = packages
    config = {
        "certificate": "server.pem",
        "privateKeyFile": "server.key",
        "configuration": "credentials.json",
        "checkpoint": "checkpoint/current.json",
        "bootstrapPublicKey": trusted_key,
        "configurationSha256": configuration_hash,
        "worker": str(worker.resolve()),
        "application": str(application.resolve()),
        "networkPolicy": {"allow": [str(address)], "deny": [],
                          "maxConnections": 8, "maxPerIp": 8},
    }
    if "EKDYS_TEST_LAN_IPV4" in os.environ:
        config["bindAddress"] = str(address)
    if extensions:
        config["extension"] = str(extensions[0].resolve())
    if storage is not None:
        config["storage"] = storage
    data = json.dumps(config, separators=(",", ":")).encode("utf-8")
    # An independently supplied digest pins this config across launch.
    with tempfile.NamedTemporaryFile(dir=directory, prefix="startup-", suffix=".json", delete=False) as target:
        target.write(data)
    return Path(target.name), hashlib.sha256(data).hexdigest()


@dataclass(frozen=True)
class _ControlCredentials:
    seed: bytes = field(repr=False)
    public_key: str
    configuration_hash: str
    startup_approvals: int


def _unique_fields(pairs):
    value = {}
    for name, field in pairs:
        if name in value:
            raise ValueError
        value[name] = field
    return value


def _lower_hex(value, length):
    return type(value) is str and len(value) == length and all(char in "0123456789abcdef" for char in value)


def _sign_payload(server, mode, seed, payload, limit, error_code):
    """Borrow a seed and sign one bounded request through owned anonymous pipes."""
    encoded = payload.encode("utf-8")
    if len(seed) != 32 or not encoded or len(encoded) > limit:
        raise RuntimeError(error_code)
    request = seed + encoded

    def exchange(process):
        deadline = time.monotonic() + 5
        output = bytearray()
        sent = 0
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdin, selectors.EVENT_WRITE)
            selector.register(process.stdout, selectors.EVENT_READ)
            while selector.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError
                for key, _ in selector.select(remaining):
                    if key.fileobj is process.stdin:
                        sent += os.write(process.stdin.fileno(), request[sent:])
                        if sent == len(request):
                            selector.unregister(process.stdin)
                            process.stdin.close()
                    else:
                        chunk = os.read(process.stdout.fileno(), 257 - len(output))
                        if not chunk:
                            selector.unregister(process.stdout)
                        else:
                            output.extend(chunk)
                            if len(output) > 256:
                                raise ValueError
        process.wait(timeout=max(0, deadline - time.monotonic()))
        return bytes(output)

    try:
        output, code, outlived = run_process_group(
            [str(server.resolve()), mode], exchange,
            cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        if code != 0 or outlived or not output.endswith(b"\n") or output.count(b"\n") != 1:
            raise ValueError
        line = output[:-1].decode("ascii")
        if not line or line.strip() != line or "\r" in line:
            raise ValueError
        proof = json.loads(line, object_pairs_hook=_unique_fields)
        if type(proof) is not dict or set(proof) != {"publicKey", "signature"}:
            raise ValueError
        for name, length in (("publicKey", 64), ("signature", 128)):
            field = proof[name]
            if not _lower_hex(field, length):
                raise ValueError
        return proof
    except (OSError, ValueError, subprocess.SubprocessError):
        raise RuntimeError(error_code) from None


def _package_authorization(directory):
    """Describe the chosen package bytes and capabilities for a signed deployment."""
    try:
        manifest_bytes = read_file(directory / "plugin.json", MANIFEST_BYTES)
        manifest = json.loads(manifest_bytes.decode("utf-8"), object_pairs_hook=_unique_fields)
        if (type(manifest) is not dict or type(manifest.get("name")) is not str
                or manifest.get("main") not in SCRIPT_ENTRIES or type(manifest.get("permissions")) is not list
                or len(manifest["permissions"]) > 8):
            raise ValueError
        capabilities = [permission["capability"] for permission in manifest["permissions"]]
        if any(type(value) is not str for value in capabilities) or len(set(capabilities)) != len(capabilities):
            raise ValueError
        source_bytes = read_file(directory / manifest["main"], SOURCE_BYTES)
    except (OSError, UnicodeError, ValueError, KeyError, TypeError):
        raise RuntimeError("authorization_package_invalid") from None
    return {"id": manifest["name"], "packageHash": package_sha256(manifest_bytes, source_bytes),
            "capabilities": capabilities}


def reference_authorization():
    """Explicit deployment ceiling for the two selected first-party packages."""
    return [_package_authorization(directory)
            for directory in (REFERENCE_APPLICATION_PACKAGE, REFERENCE_EXTENSION_PACKAGE)]


def startup_approval_count(authorization):
    """Count only selected exact-package allowances retained by the signer."""
    count = 0
    for package in reference_authorization():
        matching = [entry for entry in authorization if entry["id"] == package["id"]]
        if len(matching) == 1 and matching[0]["packageHash"] == package["packageHash"]:
            count += sum(capability in matching[0]["capabilities"] for capability in package["capabilities"])
    return count


def _sign_bootstrap_payload(server, payload):
    return _sign_payload(server, "--sign-bootstrap", secrets.token_bytes(32), payload, MAX_BOOTSTRAP_PAYLOAD_BYTES, "bootstrap_signing_failed")


def _sign_control_request(server, seed, request):
    return _sign_payload(server, "--sign-control", seed, request, 512, "control_signing_failed")


def _new_administrator(server):
    seed = secrets.token_bytes(32)
    request = json.dumps({"administrator": "administrator:owner", "nonce": "0" * 64,
                          "configurationHash": "0" * 64}, separators=(",", ":"))
    proof = _sign_control_request(server, seed, request)
    return seed, proof["publicKey"]


def create_credentials_file(path, server, *, packages=None, subjects=("subject:1", "subject:2")):
    """Store a signed verifier envelope; keep tokens and signing seed in memory."""
    credentials = [secrets.token_hex(32), secrets.token_hex(32)]
    if credentials[0] == credentials[1]:
        raise RuntimeError("credential_generation_failed")
    hashes = [hashlib.sha256(b"Ekdys bootstrap credential\0" + value.encode("ascii")).hexdigest()
              for value in credentials]
    seed, administrator_key = _new_administrator(server)
    authorization = reference_authorization() if packages is None else [
        _package_authorization(package) for package in packages
    ]
    payload = json.dumps({"administrator": {"id": "administrator:owner", "publicKey": administrator_key},
                          "authorizationState": None, "authorization": authorization,
                          "subjects": [{"id": subject, "credentialHash": value}
                                       for subject, value in zip(subjects, hashes, strict=True)]}, separators=(",", ":"))
    proof = _sign_bootstrap_payload(server, payload)
    if proof["publicKey"] == administrator_key:
        raise RuntimeError("credential_generation_failed")
    control = _ControlCredentials(seed, administrator_key, hashlib.sha256(payload.encode("utf-8")).hexdigest(),
                                  startup_approval_count(authorization) if packages is None else 0)
    temporary = None
    try:
        # NamedTemporaryFile creates mode 0600 before the first write. Replace
        # atomically so failed provisioning preserves the previous verifier file.
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                         prefix=".credentials-", delete=False) as output:
            temporary = Path(output.name)
            json.dump({"payload": payload, "signature": proof["signature"]}, output)
            output.write("\n")
        temporary.replace(path)
        return credentials, proof["publicKey"], control
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def initialize_credentials_checkpoint(server, credentials, checkpoint, trusted_key, configuration_hash):
    """Explicitly initialize one absent checkpoint using independently held pins."""
    checkpoint.parent.mkdir(mode=0o700, exist_ok=True)

    def exchange(process):
        deadline = time.monotonic() + 5
        output = bytearray()
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdout, selectors.EVENT_READ)
            while selector.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError
                for key, _ in selector.select(remaining):
                    chunk = os.read(key.fileobj.fileno(), 257 - len(output))
                    if not chunk:
                        selector.unregister(key.fileobj)
                    else:
                        output.extend(chunk)
                        if len(output) > 256:
                            raise ValueError
        process.wait(timeout=max(0, deadline - time.monotonic()))
        return bytes(output)

    try:
        output, code, outlived = run_process_group(
            [str(server.resolve()), "--initialize-credentials", str(credentials), str(checkpoint),
             trusted_key, configuration_hash], exchange,
            cwd=ROOT, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
        expected = ("configuration_initialized " + configuration_hash + "\n").encode("ascii")
        if code != 0 or outlived or output != expected:
            raise ValueError
    except (OSError, ValueError, subprocess.SubprocessError):
        raise RuntimeError("credential_checkpoint_initialization_failed") from None


class ServerProcess:
    def __init__(self, server, worker, directory, *, bootstrap_credentials=None, authorization_state=None,
                 startup_credentials=None, startup_provider_key=None,
                 packages=(REFERENCE_APPLICATION_PACKAGE, REFERENCE_EXTENSION_PACKAGE),
                 startup_consents=(), startup_config=None, expected_address=None):
        started = time.monotonic()
        self.process = None
        self.lines = queue.Queue(maxsize=128)
        self.reader_lock = threading.Lock()
        self.reader_error = None
        self.packages = packages
        if startup_config is not None and any(
            value is not None for value in (authorization_state, startup_credentials, startup_provider_key)
        ):
            raise RuntimeError("server_startup_config_conflict")
        if startup_credentials is not None and (bootstrap_credentials is None or authorization_state is None):
            raise RuntimeError("startup_credentials_requires_retained_configuration_and_state")
        if startup_credentials is not None and not _lower_hex(startup_provider_key, 64):
            raise RuntimeError("startup_credentials_requires_provider_trust")
        credential_file = directory / "credentials.json"
        checkpoint_file = directory / "checkpoint" / "current.json"
        if bootstrap_credentials is None:
            try:
                checkpoint_file.lstat()
            except FileNotFoundError:
                pass
            else:
                # Fresh provisioning must never replace material belonging to
                # an existing checkpoint. Reuse requires an explicit caller.
                raise RuntimeError("credential_checkpoint_already_initialized")
            bootstrap_credentials = create_credentials_file(credential_file, server)
            initialize = True
        else:
            # Reuse only independently retained material. Existing policy files
            # remain untouched, and the server verifies their checkpoint itself.
            initialize = False
        self.credentials, trusted_key, administrator = bootstrap_credentials
        try:
            if initialize:
                initialize_credentials_checkpoint(server, credential_file, checkpoint_file, trusted_key,
                                                  administrator.configuration_hash)
            if startup_credentials is None:
                state_arguments = ([] if authorization_state is None else
                                   ["--authorization-state", str(authorization_state[0]), authorization_state[1]])
                trust_arguments = [trusted_key, administrator.configuration_hash]
            else:
                startup_credentials_path, startup_credentials_hash, deployment = startup_credentials
                state_arguments = ["--startup-provider", startup_provider_key,
                                   "--startup-credentials", str(startup_credentials_path), startup_credentials_hash,
                                   deployment, str(authorization_state[0])]
                trust_arguments = []
            options = ["--serve", *state_arguments, str(directory / "server.pem"),
                str(directory / "server.key"), str(credential_file), str(checkpoint_file), *trust_arguments,
                str(worker.resolve()), *map(str, packages),
            ] if startup_config is None else ["--serve-config", *map(str, startup_config)]
            self.process = subprocess.Popen([str(server.resolve()), *options],
                cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, start_new_session=True,
                env={**os.environ, "EKDYS_SERVER_PORT": "0"})
            self.reader = threading.Thread(target=self.read_lines)
            self.reader.start()
            self.authenticate_control(server, administrator)
            for expected in startup_consents:
                if self.line() != expected:
                    raise RuntimeError("server_startup_approval_prompt_invalid")
                self.process.stdin.write(b"yes\n")
                self.process.stdin.flush()
            self.process.stdin.write(b"yes\n" * administrator.startup_approvals)
            self.process.stdin.flush()
            authority = str(expected_address or "localhost")
            prefix = f"ready {authority}:"
            for _ in range(8):
                ready = self.line(timeout=30)
                if not ready.startswith("ready "):
                    continue
                if not ready.startswith(prefix):
                    raise RuntimeError("server_ready_address_mismatch")
                port = ready.removeprefix(prefix)
                if (not port.isascii() or not port.isdecimal() or len(port) > 5
                        or not 0 < int(port) <= 65535):
                    raise RuntimeError("server_ready_port_invalid")
                break
            else:
                raise RuntimeError("server_start_failed")
            self.origin = "https://" + ready.removeprefix("ready ")
            self.setup_to_ready_seconds = time.monotonic() - started
        except BaseException:
            self.close()
            raise

    def authenticate_control(self, server, administrator):
        """Answer only our known child's challenge for this exact configuration."""
        deadline = time.monotonic() + 5

        def remaining():
            value = deadline - time.monotonic()
            if value <= 0:
                raise RuntimeError("server_control_authentication_timeout")
            return value

        challenge = self.line(timeout=remaining())
        prefix = "control_challenge "
        if not challenge.startswith(prefix):
            raise RuntimeError("server_control_challenge_invalid")
        request = challenge[len(prefix):]
        if not request or len(request.encode("utf-8")) > 512:
            raise RuntimeError("server_control_challenge_invalid")
        try:
            value = json.loads(request, object_pairs_hook=_unique_fields)
        except ValueError:
            raise RuntimeError("server_control_challenge_invalid") from None
        if (type(value) is not dict or set(value) != {"administrator", "nonce", "configurationHash"}
                or value["administrator"] != "administrator:owner" or not _lower_hex(value["nonce"], 64)
                or value["configurationHash"] != administrator.configuration_hash):
            raise RuntimeError("server_control_challenge_invalid")
        proof = _sign_control_request(server, administrator.seed, request)
        if proof["publicKey"] != administrator.public_key:
            raise RuntimeError("server_control_signer_mismatch")
        remaining()
        self.process.stdin.write(("authenticate " + proof["signature"] + "\n").encode("ascii"))
        self.process.stdin.flush()
        if self.line(timeout=remaining()) != "control_authenticated":
            raise RuntimeError("server_control_authentication_failed")

    def read_lines(self):
        try:
            # Each fixed control response fits within 4 KiB at u64 saturation.
            while True:
                raw_line = self.process.stdout.readline(MAX_CONTROL_LINE_BYTES)
                if not raw_line:
                    self.set_reader_error("server_control_closed")
                    return
                if not raw_line.endswith(b"\n"):
                    self.set_reader_error("server_control_line_limit" if len(raw_line) == MAX_CONTROL_LINE_BYTES
                                       else "server_control_incomplete_line")
                    return
                try:
                    # Remove only the LF/CRLF framing. Preserve every other
                    # content byte so whitespace cannot normalize an altered
                    # permission prompt into an approved request.
                    self.lines.put_nowait(raw_line[:-1].removesuffix(b"\r").decode("utf-8"))
                except queue.Full:
                    self.set_reader_error("server_control_queue_full")
                    return
        except (OSError, UnicodeError):
            self.set_reader_error("server_control_read_failed")

    def set_reader_error(self, code):
        with self.reader_lock:
            self.reader_error = code
            # There is one producer. A nonempty queue already wakes its reader;
            # an empty one needs a terminal marker instead of a timeout or poll.
            if self.lines.empty():
                self.lines.put_nowait(None)

    def line(self, timeout=10):
        with self.reader_lock:
            if self.reader_error and (self.reader_error != "server_control_closed" or self.lines.empty()):
                raise RuntimeError(self.reader_error)
        try:
            line = self.lines.get(timeout=timeout)
        except queue.Empty:
            with self.reader_lock:
                raise RuntimeError(self.reader_error or "server_control_timeout") from None
        with self.reader_lock:
            # EOF preserves complete responses already queued before closure.
            # Loss, invalid encoding or a broken line makes the channel invalid.
            if self.reader_error and (line is None or self.reader_error != "server_control_closed"):
                raise RuntimeError(self.reader_error)
        return line

    def _request(self, command):
        self.process.stdin.write((command + "\n").encode("utf-8"))
        self.process.stdin.flush()
        return self.line()

    def control(self, command):
        if self._request(command) != "control_ok":
            raise RuntimeError("server_control_rejected")

    @staticmethod
    def _approval_prompt(command, *, allow,
                         packages=(REFERENCE_APPLICATION_PACKAGE, REFERENCE_EXTENSION_PACKAGE)):
        application, *extensions = packages
        extension = extensions[0] if extensions else None
        selection = {
            "approve app": (application, "host.app.handle"),
            "approve record read": (application, "host.record.read"),
            "approve record write": (application, "host.record.write"),
            "approve media": (application, "host.media.decode"),
            "approve storage read": (application, "host.storage.read"),
            "approve storage write": (application, "host.storage.write"),
            "approve extension subscribe": (extension, "host.event.subscribe"),
            "approve extension read": (extension, "host.event.read"),
            "approve extension invoke": (extension, "host.app.invoke"),
        }.get(command)
        if selection is None or selection[0] is None or type(allow) is not bool:
            raise RuntimeError("server_approval_command_invalid")
        package, capability = selection
        try:
            manifest = json.loads((package / "plugin.json").read_text())
            permissions = [item for item in manifest["permissions"] if item["capability"] == capability]
            if (len(permissions) != 1 or not isinstance(manifest["name"], str) or not manifest["name"]
                    or any(not isinstance(permissions[0][field], str) or not permissions[0][field]
                           for field in ("scope", "purpose"))):
                raise ValueError("invalid_reference_permission")
            permission = permissions[0]
            expected = (f"consent {manifest['name']} {capability} {permission['scope']} 900s "
                        f"{json.dumps(permission['purpose'], ensure_ascii=False)} [yes/deny]")
        except (OSError, ValueError, KeyError, TypeError):
            raise RuntimeError("server_approval_manifest_invalid") from None
        return expected

    def approve(self, command, *, allow):
        """Confirm one exact reference-package permission after its real prompt."""
        expected = self._approval_prompt(command, allow=allow, packages=self.packages)
        if self._request(command) != expected:
            # Leave an unexpected request unapproved. The caller's ordinary
            # cleanup owns this process; never guess or send a recovery yes.
            raise RuntimeError("server_approval_prompt_invalid")
        response = self._request("yes" if allow else "deny")
        if allow and response.startswith("control_rejected "):
            raise RuntimeError("server_approval_rejected")
        denied = "extension_consent_denied" if command.startswith("approve extension") else "application_consent_denied"
        if response != ("control_ok" if allow else "control_rejected " + denied):
            raise RuntimeError("server_approval_result_invalid")

    def metrics(self):
        return json.loads(self._request("metrics"))

    def executions(self):
        return parse_executions(self._request("executions"))

    def status(self):
        raw = self._request("status")
        try:
            value = json.loads(raw, object_pairs_hook=_unique_fields)
        except ValueError:
            raise RuntimeError("server_status_invalid") from None
        if (not isinstance(value, dict)
                or set(value) != {"authorization_locked", "application", "extension", "execution", "rejected"}
                or type(value["rejected"]) is not int or value["rejected"] < 0
                or not isinstance(value["execution"], dict)
                or set(value["execution"]) != {"count", "max_us", "total_us"}
                or any(type(n) is not int or n < 0 for n in value["execution"].values())
                or value["execution"]["max_us"] > value["execution"]["total_us"]
                or type(value["authorization_locked"]) is not bool):
            raise RuntimeError("server_status_invalid")
        for name in ("application", "extension"):
            entry = value[name]
            if name == "extension" and entry is None:
                continue
            expected = {"id", "state", "call_error"}
            if name == "application" and isinstance(entry, dict) and entry.get("administration") is True:
                expected.add("administration")
            if (not isinstance(entry, dict) or set(entry) != expected
                    or not isinstance(entry["id"], str) or not entry["id"]
                    or not isinstance(entry["state"], str)
                    or entry["state"] not in ("installed", "enabled", "disabled")
                    or not (entry["call_error"] is None
                            or isinstance(entry["call_error"], str) and entry["call_error"])):
                raise RuntimeError("server_status_invalid")
        return value

    def shutdown(self):
        """Require a live server to accept quit and exit successfully."""
        if self.process is None:
            raise RuntimeError("server_not_running")
        process = self.process
        try:
            if process.poll() is not None:
                raise RuntimeError("server_exited_before_shutdown")
            try:
                process.stdin.write(b"quit\n")
                process.stdin.flush()
            except OSError:
                raise RuntimeError("server_shutdown_control_failed") from None
            try:
                code = process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                raise RuntimeError("server_shutdown_timeout") from None
            if code:
                raise RuntimeError("server_shutdown_failed")
        finally:
            self.close()

        # close joins the sole reader before releasing its pipes. Only clean
        # EOF can qualify an otherwise successful shutdown; exit 0 must not
        # conceal lost, malformed or unreadable final control output.
        with self.reader_lock:
            if self.reader_error != "server_control_closed":
                raise RuntimeError(self.reader_error or "server_control_read_failed")

    def close(self):
        """Release owned resources after any outcome, without claiming success."""
        if self.process is None:
            return
        process = self.process
        try:
            cleanup_process_group(process)
            if hasattr(self, "reader") and self.reader.ident is not None:
                self.reader.join(timeout=5)
                if self.reader.is_alive():
                    raise RuntimeError("server_reader_cleanup_failed")
        finally:
            try:
                process.stdin.close()
            except OSError:
                raise RuntimeError("server_pipe_cleanup_failed") from None
            finally:
                try:
                    process.stdout.close()
                except OSError:
                    raise RuntimeError("server_pipe_cleanup_failed") from None
                finally:
                    if process.poll() is not None:
                        self.process = None
