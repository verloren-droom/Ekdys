"""Supervised controlling-PTY fixture; synthetic inputs only."""
import errno
import os
import select
import signal
import subprocess
import sys
import termios
import time

BOOT = r"""
import os,sys
saved=[os.dup(i) for i in range(3)]
os.login_tty(int(sys.argv[1]))
for i,fd in enumerate(saved):
    os.dup2(fd,i);os.close(fd)
pid=os.fork()
if pid==0:
    os.execv(sys.argv[4],sys.argv[4:])
_,status=os.waitpid(pid,0)
code=os.waitstatus_to_exitcode(status)
os.write(int(sys.argv[2]),str(code).encode()+b'\n')
os.read(int(sys.argv[3]),1)
sys.exit(code)
"""


class Terminal:
    def __init__(self, binary, arguments, *, pending_input=False, cwd=None):
        self.master, self.slave = os.openpty()
        self.original = termios.tcgetattr(self.slave)
        if pending_input:
            startup = self.original.copy()
            startup[3] |= termios.PENDIN
            termios.tcsetattr(self.slave, termios.TCSANOW, startup)
        self.data = b""
        self.cursor = 0
        self.done, child_done = os.pipe()
        child_ack, self.ack = os.pipe()
        self.child = subprocess.Popen(
            [sys.executable, "-c", BOOT, str(self.slave), str(child_done), str(child_ack), str(binary), *map(str, arguments)],
            cwd=cwd, pass_fds=(self.slave, child_done, child_ack), stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        os.close(child_done)
        os.close(child_ack)

    def until(self, marker):
        marker = marker.encode()
        deadline = time.monotonic() + 10
        while marker not in self.data[self.cursor:]:
            if time.monotonic() >= deadline:
                raise AssertionError("controlling terminal prompt deadline")
            if len(self.data) > 16384:
                raise AssertionError("controlling terminal output budget")
            ready = select.select([self.master, self.done], [], [], 0.1)[0]
            if self.done in ready:
                try:
                    os.write(self.ack, b'x')
                except BrokenPipeError:
                    pass
                _, error = self.child.communicate(timeout=2)
                raise AssertionError("command exited before prompt: " + error.decode())
            if self.master in ready:
                try:
                    part = os.read(self.master, 4096)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
                    part = b""
                if not part:
                    _, error = self.child.communicate(timeout=2)
                    raise AssertionError("controlling terminal closed before expected prompt: " + error.decode())
                self.data += part
        self.cursor = self.data.index(marker, self.cursor) + len(marker)
        return self.data

    def answer(self, prompt, text):
        self.until(prompt)
        if termios.tcgetattr(self.slave)[3] & termios.ECHO:
            raise AssertionError("secret input was not protected against terminal echo")
        os.write(self.master, text.encode() + b"\n")

    def finish(self, success=True, timeout=10):
        deadline = time.monotonic() + timeout
        while True:
            ready = select.select([self.done, self.master], [], [], 0.1)[0]
            if self.master in ready:
                self.data += os.read(self.master, 4096)
            if self.done in ready:
                break
            if time.monotonic() > deadline:
                raise AssertionError("controlling terminal exit deadline")
        os.read(self.done, 16)
        restored = termios.tcgetattr(self.slave) == self.original
        os.write(self.ack, b'x')
        output, error = self.child.communicate(timeout=10)
        if (self.child.returncode == 0) != success:
            raise AssertionError("unexpected terminal command result: " + error.decode())
        if output:
            raise AssertionError("terminal command wrote to stdout")
        if not restored:
            raise AssertionError("terminal mode was not restored")
        return error

    def close(self):
        if self.child.poll() is None:
            os.killpg(self.child.pid, signal.SIGKILL)
            # TCSAFLUSH may wait for the PTY consumer on Darwin. Keep draining
            # our own endpoint during cleanup; no fixture I/O survives failure.
            deadline = time.monotonic() + 3
            while self.child.poll() is None and time.monotonic() < deadline:
                if select.select([self.master], [], [], .05)[0]:
                    try:
                        os.read(self.master, 4096)
                    except OSError:
                        break
        self.child.communicate(timeout=5)
        os.close(self.master)
        os.close(self.slave)
        os.close(self.done)
        os.close(self.ack)
