"""Synthetic worker faults for the executor's local protocol/lifecycle tests."""

import os
import sys
import time

initial_directory = os.getcwd()
os.chdir("/")

MAX_FRAME = 1_048_576
MAX_REQUEST_FRAME = 8 * 1024 * 1024
WORKER_REPORT = {
    "request_read_us": 5,
    "limits_applied_us": 3,
    "evaluation_finished_us": 11,
}
mode = sys.argv[1]
if len(sys.argv) > 2:
    # Record the process before loading the protocol helpers. The parent
    # must never see a partial PID when it checks cancellation and reaping.
    pid_path = sys.argv[2]
    temporary = pid_path + ".new"
    with open(temporary, "w", encoding="ascii") as output:
        output.write(str(os.getpid()))
    os.replace(temporary, pid_path)

if mode == "no-read":
    time.sleep(30)
    sys.exit(0)
if mode == "exit":
    sys.exit(7)

import json
import struct


def finish_output():
    import socket
    with socket.socket(fileno=1) as output:
        output.shutdown(socket.SHUT_WR)


def emit_bytes(body, declared=None):
    sys.stdout.buffer.write(struct.pack(">I", len(body) if declared is None else declared))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()


def emit(kind="ok", data="null", **extra):
    value = {"protocolVersion": 1, "kind": kind, "data": data, "worker": None}
    value.update(extra)
    emit_bytes(json.dumps(value, ensure_ascii=False).encode("utf-8"))


if mode == "early-oversized-header":
    emit_bytes(b"", declared=MAX_FRAME + 1)
    # Keep the peer alive so this tests frame rejection during request
    # backpressure, rather than racing a closed-pipe classification.
    time.sleep(30)
    sys.exit(0)

def read_frame(interaction=False):
    header = sys.stdin.buffer.read(4)
    assert len(header) == 4
    length = struct.unpack(">I", header)[0]
    assert 0 < length <= (MAX_FRAME if interaction else MAX_REQUEST_FRAME)
    body = sys.stdin.buffer.read(length)
    assert len(body) == length
    if interaction:
        assert body[0] == 2
        body = body[1:]
    return json.loads(body)


if mode in {"resource-ok", "interactive-resource-ok", "resource-no-terminal"}:
    request = read_frame()
    assert request["resources"][0]["bytes"] == 1
    if mode == "interactive-resource-ok":
        assert request["mode"] == "interactive"
        emit_bytes(b'\x02{"request":true}')
        assert read_frame(interaction=True) == {"reply": True}
    emit_bytes(struct.pack(">BIQI", 3, 0, 0, 1))
    assert sys.stdin.buffer.read(1) == b"x"
    if mode != "resource-no-terminal":
        emit(data="true")
        finish_output()
        assert sys.stdin.buffer.read(1) == b""
    sys.exit(0)


if mode.startswith("interactive-"):
    request = read_frame()
    assert request["protocolVersion"] == 1
    assert request["mode"] == "interactive"
    if mode.startswith("interactive-early-"):
        emit(kind="ok" if mode == "interactive-early-success" else "error", data="null" if mode == "interactive-early-success" else "deadline_exceeded")
        if mode == "interactive-early-trailing":
            sys.stdout.buffer.write(b"x")
            sys.stdout.buffer.flush()
        elif mode == "interactive-early-failed-exit":
            sys.exit(7)
    elif mode == "interactive-untagged-request":
        emit_bytes(b'{"request":true}')
    elif mode == "interactive-invalid-request":
        emit_bytes(b'\x02{"duplicate":1,"duplicate":2}')
    elif mode == "interactive-oversized-request":
        emit_bytes(b"", declared=MAX_FRAME + 1)
    else:
        emit_bytes(b'\x02{"request":true}')
        reply = read_frame(interaction=True)
        assert reply == {"reply": True}
        assert sys.stdin.buffer.read() == b""
        if mode == "interactive-runtime-error":
            emit(kind="error", data="deadline_exceeded", worker=WORKER_REPORT)
        else:
            emit(data='{"continued":true}')
        if mode == "interactive-trailing":
            sys.stdout.buffer.write(b"x")
            sys.stdout.buffer.flush()
        elif mode == "interactive-second-frame":
            emit()
        elif mode == "interactive-failed-exit":
            sys.exit(7)
        elif mode == "interactive-late-exit":
            finish_output()
            time.sleep(30)
    sys.exit(0)

request = read_frame()
assert sys.stdin.buffer.read(1) == b""
assert request["protocolVersion"] == 1

if mode == "echo":
    emit(data=request["input"])
elif mode == "initial-directory":
    # Observe before the fixture's own chdir, so it cannot mask spawn policy.
    emit(data=json.dumps(initial_directory))
elif mode == "process-group":
    emit(data=json.dumps({
        "own": os.getpgrp() == os.getpid(),
        "separateParent": os.getpgrp() != os.getpgid(os.getppid()),
    }))
elif mode == "terminate-own-group":
    import signal
    # Never signal a shared group, including when exercising the old launcher.
    if os.getpgrp() != os.getpid():
        emit(data="false")
    else:
        os.killpg(os.getpgrp(), signal.SIGKILL)
        raise AssertionError("own group termination returned")
elif mode == "missing-worker":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","data":"null"}')
elif mode == "worker-report":
    emit(data=request["input"], worker=WORKER_REPORT)
elif mode == "worker-report-zero":
    emit(worker={key: 0 for key in WORKER_REPORT})
elif mode == "worker-report-saturated":
    emit(worker={key: 18_446_744_073_709_551_615 for key in WORKER_REPORT})
elif mode == "worker-report-error":
    emit(kind="error", data="script_execution", worker=WORKER_REPORT)
elif mode == "worker-report-invalid-output":
    emit(data='{"x":1,"x":2}', worker=WORKER_REPORT)
elif mode == "worker-report-unknown-error":
    emit(kind="error", data="untrusted_exception_body", worker=WORKER_REPORT)
elif mode == "worker-report-truncated":
    body = json.dumps({"protocolVersion": 1, "kind": "ok", "data": "null",
                       "worker": WORKER_REPORT}).encode("utf-8")
    emit_bytes(body[:-1], declared=len(body))
elif mode == "worker-report-then-fail":
    emit(worker=WORKER_REPORT)
    sys.exit(7)
elif mode == "worker-report-type":
    emit(worker="synthetic-invalid-report")
elif mode == "worker-report-missing-field":
    emit(worker={key: value for key, value in WORKER_REPORT.items()
                 if key != "limits_applied_us"})
elif mode in ("worker-report-boolean", "worker-report-negative", "worker-report-float",
              "worker-report-null-field", "worker-report-overflow"):
    value = {"worker-report-boolean": True, "worker-report-negative": -1,
             "worker-report-float": 3.0, "worker-report-null-field": None,
             "worker-report-overflow": 18_446_744_073_709_551_616}[mode]
    emit(worker={**WORKER_REPORT, "request_read_us": value})
elif mode == "worker-report-reversed-limits":
    emit(worker={**WORKER_REPORT, "limits_applied_us": 6})
elif mode == "worker-report-reversed-evaluation":
    emit(worker={**WORKER_REPORT, "evaluation_finished_us": 4})
elif mode == "worker-report-extra-field":
    emit(worker={**WORKER_REPORT, "extra": 0})
elif mode == "worker-report-duplicate-field":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","data":"null","worker":'
               b'{"request_read_us":3,"request_read_us":3,"limits_applied_us":5,'
               b'"evaluation_finished_us":11}}')
elif mode == "worker-report-escaped-duplicate-field":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","data":"null","worker":'
               b'{"request_read_us":3,"\\u0072equest_read_us":3,"limits_applied_us":5,'
               b'"evaluation_finished_us":11}}')
elif mode == "worker-report-duplicate-outer-field":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","data":"null",'
               b'"worker":null,"worker":null}')
elif mode == "limits-unavailable":
    sys.exit(78)
elif mode == "fragmented-response":
    body = json.dumps({
        "protocolVersion": 1, "kind": "ok", "data": request["input"], "worker": None,
    }, ensure_ascii=False).encode("utf-8")
    header = struct.pack(">I", len(body))
    fragments = (header[:1], header[1:3], header[3:],
                 body[:1], body[1:4096], body[4096:])
    for index, fragment in enumerate(fragments):
        sys.stdout.buffer.write(fragment)
        sys.stdout.buffer.flush()
        if index + 1 < len(fragments):
            # Exercise separate readiness observations without making the
            # executor's correctness depend on a latency assertion.
            time.sleep(0.005)
elif mode == "environment":
    emit(data=json.dumps({
        "hasSecret": "EKDYS_SYNTHETIC_ENV_SENTINEL" in os.environ,
        "hasPath": "PATH" in os.environ,
        "cwd": os.getcwd(),
        "pid": os.getpid(),
    }))
elif mode == "inherited-channel":
    descriptor, expected_device, expected_inode = map(int, sys.argv[3:6])
    try:
        observed = os.fstat(descriptor)
        inherited = (observed.st_dev, observed.st_ino) == (expected_device, expected_inode)
    except OSError:
        inherited = False
    emit(data=json.dumps({"inherited": inherited}))
elif mode == "error":
    emit(kind="error", data="script_execution")
elif mode == "unknown-error":
    emit(kind="error", data="untrusted_exception_body")
elif mode == "nothing":
    pass
elif mode == "partial-header":
    sys.stdout.buffer.write(b"\x00\x00")
elif mode == "partial-body":
    emit_bytes(b"{}", declared=100)
elif mode == "empty-frame":
    emit_bytes(b"")
elif mode == "invalid-utf8":
    emit_bytes(b"\xff")
elif mode == "invalid-json":
    emit_bytes(b"{")
elif mode == "unknown-field":
    emit(confirmed=True)
elif mode == "duplicate-field":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","data":"null","data":"true","worker":null}')
elif mode == "escaped-duplicate-field":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","data":"null","\\u0064ata":"true","worker":null}')
elif mode == "wrong-version":
    emit(protocolVersion=2)
elif mode == "string-version":
    emit(protocolVersion="1")
elif mode == "float-version":
    emit(protocolVersion=1.0)
elif mode == "wrong-kind":
    emit(kind={"ok": None})
elif mode == "wrong-data-type":
    emit(data={"nested": "null"})
elif mode == "missing-field":
    emit_bytes(b'{"protocolVersion":1,"kind":"ok","worker":null}')
elif mode == "invalid-output":
    emit(data='{"x":1,"x":2}')
elif mode == "unsafe-output":
    emit(data="9007199254740992")
elif mode == "deep-output":
    emit(data="[" * 33 + "null" + "]" * 33)
elif mode == "oversized-output":
    emit(data='"' + "x" * 65_535 + '"')
elif mode == "extra-byte":
    emit()
    sys.stdout.buffer.write(b"x")
elif mode == "second-frame":
    emit()
    emit()
elif mode == "read-then-hang":
    time.sleep(30)
elif mode == "response-eof-then-exit":
    emit(data=request["input"], worker=WORKER_REPORT)
    finish_output()
    from pathlib import Path
    ready = Path(pid_path).with_suffix(".ready")
    release = Path(pid_path).with_suffix(".release")
    ready.write_text("response EOF", encoding="ascii")
    deadline = time.monotonic() + 5
    while not release.exists():
        if time.monotonic() >= deadline:
            raise TimeoutError("test did not release the worker exit boundary")
        time.sleep(0.002)
elif mode in ("response-then-hang", "response-eof-then-hang"):
    emit(worker=WORKER_REPORT)
    if mode == "response-eof-then-hang":
        finish_output()
    if len(sys.argv) > 3:
        with open(sys.argv[3], "w", encoding="ascii") as marker:
            marker.write("response flushed")
    time.sleep(30)
elif mode == "response-then-fail":
    emit()
    sys.exit(7)
elif mode in ("exact-frame-boundary", "exact-frame-boundary-extra-byte"):
    body = b'{"protocolVersion":1,"kind":"ok","data":"null","worker":null}'
    emit_bytes(b" " * (MAX_FRAME - len(body)) + body)
    if mode == "exact-frame-boundary-extra-byte":
        sys.stdout.buffer.write(b"x")
else:
    raise AssertionError("unknown synthetic worker fixture")
