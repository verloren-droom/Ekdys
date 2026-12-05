"""Bounded pipe capture and stage handling for finite POSIX checks."""
from collections import deque
import json
import os
import selectors
import signal
import subprocess
import time

from scripts import ROOT
from scripts.ekdys_tools.processes import cleanup_process_group
from scripts.ekdys_tools.validation import require, unique_fields


REAP_TIMEOUT = 5


class CheckProcess:
    """Own one finite child, its pipes and its complete process group."""
    def __init__(self, command, environment, timeout=10, budget=8192, *, stages=True):
        self.process = subprocess.Popen(command, cwd=ROOT, env=environment,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.PIPE, bufsize=0,
                                        start_new_session=True)
        self.deadline = time.monotonic() + timeout
        self.budget = budget
        # Structured checks can consume newline-delimited stages. Raw capture
        # retains the same output budget without staging or parsing it.
        self.stages = stages
        self.output = {"stdout": bytearray(), "stderr": bytearray()}
        self.pending = bytearray()
        self.lines = deque()
        self.selector = None
        try:
            self.selector = selectors.DefaultSelector()
            for name in self.output:
                pipe = getattr(self.process, name)
                os.set_blocking(pipe.fileno(), False)
                self.selector.register(pipe, selectors.EVENT_READ, name)
        except BaseException:
            self.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, _kind, _error, _traceback):
        self.close()

    def close(self):
        try:
            descendants = cleanup_process_group(self.process)
        finally:
            if self.selector is not None:
                self.selector.close()
            for pipe in (self.process.stdin, self.process.stdout, self.process.stderr):
                pipe.close()
        require(not descendants, "storage_check_live_descendants")

    def send(self, data, eof=False):
        require(self.process.stdin.write(data) == len(data), "storage_check_short_write")
        if eof:
            self.process.stdin.close()

    def pump(self):
        remaining = self.deadline - time.monotonic()
        require(remaining > 0, "storage_check_child_deadline")
        for event, _ in self.selector.select(min(remaining, 0.1)):
            chunk = os.read(event.fileobj.fileno(), 4096)
            if not chunk:
                self.selector.unregister(event.fileobj)
                continue
            name = event.data
            output = self.output[name]
            require(len(output) + len(chunk) <= self.budget, "storage_check_output_limit")
            output.extend(chunk)
            if name == "stdout" and self.stages:
                self.pending.extend(chunk)
                while b"\n" in self.pending:
                    line, _, rest = self.pending.partition(b"\n")
                    require(len(line) <= 4096, "storage_check_line_limit")
                    self.lines.append(bytes(line))
                    self.pending[:] = rest
                require(len(self.pending) <= 4096, "storage_check_line_limit")

    def line(self):
        require(self.stages, "storage_check_stages_disabled")
        while not self.lines:
            require(bool(self.selector.get_map()), "storage_check_missing_stage")
            self.pump()
        try:
            return json.loads(self.lines.popleft(), object_pairs_hook=unique_fields)
        except (ValueError, UnicodeError) as error:
            raise RuntimeError("storage_check_invalid_stage") from error

    def finish(self):
        if not self.process.stdin.closed:
            self.process.stdin.close()
        while self.selector.get_map():
            self.pump()
        require(not self.pending, "storage_check_incomplete_output")
        remaining = self.deadline - time.monotonic()
        require(remaining > 0, "storage_check_child_deadline")
        try:
            return self.process.wait(timeout=remaining)
        except subprocess.TimeoutExpired as error:
            raise RuntimeError("storage_check_child_deadline") from error

    def crash(self):
        """Inject SIGKILL into this live direct child before closing its input."""
        require(self.process.poll() is None, "storage_check_crash_not_running")
        try:
            self.process.kill()
        except ProcessLookupError:
            raise RuntimeError("storage_check_crash_failed") from None
        # Reap the killed direct owner before output validation can fail. This
        # cleanup budget does not renew the original deadline used by finish.
        try:
            self.process.wait(timeout=REAP_TIMEOUT)
        except subprocess.TimeoutExpired as error:
            raise RuntimeError("storage_check_child_reap_deadline") from error
        code = self.finish()
        require(code == -signal.SIGKILL and not self.output["stderr"] and not self.lines,
                "storage_check_crash_failed")
        return code
