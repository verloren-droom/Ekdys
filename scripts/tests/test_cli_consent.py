"""Finite synthetic confirmation journeys through the actual local CLI PTY."""
from contextlib import contextmanager
import errno
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time
import tty
import unittest

from scripts import ROOT
from scripts.ekdys_tools.processes import cleanup_process_group
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir


WAIT_SECONDS = 5
MAX_OUTPUT_BYTES = 8192
INSTALL_PROMPT = b"Install this local package without granting permissions? [y/N] "
ECHO_PROMPT = b"required / this process, up to 1 hour? [y/N] "
STATUS_PROMPT = b"optional / this process, up to 1 hour? [y/N] "
COMPLETED = b"Probe completed; result matched synthetic input (payload not logged)."
REVOKED = b"Revoked host.echo; in-flight ticket rejected; plugin state: Disabled."


class Dialogue:
    def __init__(self, process, master):
        self.process = process
        self.master = master
        self.stdout = bytearray()
        self.stderr = bytearray()
        self.readers = {master: self.stdout, process.stderr.fileno(): self.stderr}
        self.consumed = 0
        for descriptor in self.readers:
            os.set_blocking(descriptor, False)

    def read_step(self, deadline):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("CLI confirmation journey exceeded its observation deadline")
        if not self.readers:
            try:
                self.process.wait(timeout=remaining)
            except subprocess.TimeoutExpired:
                raise TimeoutError("CLI kept running after closing its output") from None
            return
        ready, _, _ = select.select(list(self.readers), [], [], remaining)
        for descriptor in ready:
            try:
                remaining_bytes = MAX_OUTPUT_BYTES - len(self.stdout) - len(self.stderr)
                chunk = os.read(descriptor, min(1024, remaining_bytes + 1))
            except BlockingIOError:
                continue
            except OSError as error:
                if descriptor != self.master or error.errno != errno.EIO:
                    raise
                chunk = b""  # A closed PTY slave reports EIO on some Unix systems.
            if not chunk:
                self.readers.pop(descriptor)
                continue
            self.readers[descriptor].extend(chunk)
            if len(self.stdout) + len(self.stderr) > MAX_OUTPUT_BYTES:
                raise RuntimeError("CLI confirmation output exceeded its byte budget")

    def wait_for(self, marker):
        deadline = time.monotonic() + WAIT_SECONDS
        while True:
            found = self.stdout.find(marker, self.consumed)
            if found != -1:
                self.consumed = found + len(marker)
                return
            if self.process.poll() is not None and not self.readers:
                raise RuntimeError(f"CLI exited before confirmation prompt: {marker!r}")
            self.read_step(deadline)

    def send(self, data):
        written = os.write(self.master, data)
        if written != len(data):
            raise RuntimeError("short synthetic confirmation write")

    def wait_for_exit(self):
        deadline = time.monotonic() + WAIT_SECONDS
        try:
            while self.process.poll() is None or self.readers:
                self.read_step(deadline)
        except TimeoutError:
            return None
        return self.process.returncode


@contextmanager
def running_cli(package="tests/fixtures/plugins/probe-js", *options):
    master, slave = os.openpty()
    process = None
    try:
        # Preserve exact UTF-8 bytes, LF/CRLF and the absence of a newline.
        tty.setraw(slave)
        process = subprocess.Popen(
            [str(cargo_target_dir(os.environ) / "debug/ekdys-cli"), "run", package, *options],
            cwd=ROOT, stdin=slave, stdout=slave, stderr=subprocess.PIPE,
            start_new_session=True,
        )
        os.close(slave)
        slave = None
        yield Dialogue(process, master)
    finally:
        try:
            if process is not None and cleanup_process_group(process):
                raise RuntimeError("CLI exited with live descendants; owned group terminated")
        finally:
            try:
                if process is not None:
                    process.stderr.close()
            finally:
                try:
                    os.close(master)
                finally:
                    if slave is not None:
                        os.close(slave)


class CliConsentTests(unittest.TestCase):
    def test_status_uses_the_selected_ticket_and_only_reports_host_state(self):
        with tempfile.TemporaryDirectory() as directory:
            package = Path(directory)
            manifest = json.loads((ROOT / "tests/fixtures/plugins/probe-js/plugin.json").read_text())
            manifest["name"] = "dev.test.local"
            manifest["permissions"][0]["required"] = False
            (package / "plugin.json").write_text(json.dumps(manifest))
            program = package / "plugin.js"
            selection = ("--action", "host.status")
            program.write_text("globalThis.handle = () => ({capability:'host.echo',payload:null});")
            with running_cli(package, *selection) as changed:
                changed.wait_for(INSTALL_PROMPT)
                changed.send(b"y\n")
                changed.wait_for(STATUS_PROMPT)
                changed.send(b"y\n")
                self.assertEqual(changed.wait_for_exit(), 1)
                self.assertEqual(changed.stderr, b"capability_changed\n")

            program.write_text("globalThis.handle = input => ({capability:input.capability,"
                               "payload:{id:'dev.test.other',state:'disabled'}});")
            for approve in (False, True):
                with running_cli(package, *selection) as run:
                    run.wait_for(INSTALL_PROMPT)
                    run.send(b"y\n")
                    run.wait_for(STATUS_PROMPT)
                    self.assertIn(b"Allow host.status", run.stdout)
                    self.assertNotIn(b"Allow host.echo", run.stdout)
                    run.send(b"y\n" if approve else b"n\n")
                    self.assertEqual(run.wait_for_exit(), 0 if approve else 1)
                    self.assertNotIn(b"dev.test.other", run.stdout)
                    if approve:
                        self.assertIn(b'{"id":"dev.test.local","state":"enabled"}', run.stdout)
                    else:
                        self.assertEqual(run.stderr, b"permission_denied\n")

            manifest["permissions"].pop(0)
            (package / "plugin.json").write_text(json.dumps(manifest))
            with running_cli(package, "--action", "host.echo") as missing:
                self.assertEqual(missing.wait_for_exit(), 1)
                self.assertEqual(missing.stderr, b"permission_undeclared\n")
                self.assertEqual(missing.stdout, b"")
            with running_cli(package) as automatic:
                automatic.wait_for(INSTALL_PROMPT)
                automatic.send(b"y\n")
                automatic.wait_for(STATUS_PROMPT)
                automatic.send(b"y\n")
                self.assertEqual(automatic.wait_for_exit(), 0)
                self.assertIn(b'{"id":"dev.test.local","state":"enabled"}', automatic.stdout)

    def test_full_unterminated_replies_reject_then_new_cli_recovers(self):
        failures = []
        for stage in ["install", "required permission"]:
            with running_cli() as blocked:
                blocked.wait_for(INSTALL_PROMPT)
                if stage == "required permission":
                    blocked.send(b"y\n")
                    blocked.wait_for(ECHO_PROMPT)
                blocked.send(b"y" + b" " * 127)
                # Keep the master open: neither a 129th byte nor EOF can rescue
                # a reader that still waits beyond the 128-byte budget.
                rejected = blocked.wait_for_exit()
                failures.append((stage, rejected, bytes(blocked.stdout), bytes(blocked.stderr)))

        # Complete cleanup and a fresh legal execution before boundary asserts.
        with running_cli() as recovered:
            recovered.wait_for(INSTALL_PROMPT)
            recovered.send(b"y" + b" " * 126 + b"\n")
            recovered.wait_for(ECHO_PROMPT)
            recovered.send(b"Y" + b" " * 125 + b"\r\n")
            recovery = recovered.wait_for_exit()
            recovery_stdout = bytes(recovered.stdout)
            recovery_stderr = bytes(recovered.stderr)

        self.assertEqual(recovery, 0, recovery_stderr)
        self.assertEqual(recovery_stderr, b"")
        self.assertIn(COMPLETED, recovery_stdout)
        self.assertIn(REVOKED, recovery_stdout)
        self.assertNotIn(STATUS_PROMPT, recovery_stdout)
        for stage, rejected, rejected_stdout, rejected_stderr in failures:
            with self.subTest(stage=stage):
                self.assertEqual(rejected, 1, "full unterminated confirmation must finish while PTY remains open")
                self.assertEqual(rejected_stderr, b"confirmation_too_long\n")
                self.assertNotIn(COMPLETED, rejected_stdout)
                self.assertNotIn(REVOKED, rejected_stdout)


if __name__ == "__main__":
    unittest.main()
