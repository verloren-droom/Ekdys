"""POSIX cleanup for commands whose complete process group we own."""
import os
import signal
import subprocess
import threading
import time
from contextlib import ExitStack


CLEANUP_TIMEOUT = 5


def exit_on_signal(signum, _frame):
    raise SystemExit(128 + signum)


def run_process_group(args, operation, **options):
    """Own creation, synchronous use, group cleanup and pipes in one scope.

    Delay existing Python interruption handlers only until Popen is owned by
    the cleanup try. This does not block signals or change the child's mask.
    Return the operation result, direct exit code and exited-owner violation.
    """
    process = None
    handlers = {}
    pending = None

    def defer(signum, frame):
        nonlocal pending
        if pending is None:
            pending = (handlers[signum], signum, frame)

    def restore():
        for signum, handler in tuple(handlers.items()):
            signal.signal(signum, handler)
            del handlers[signum]

    def replay():
        nonlocal pending
        if pending is not None:
            handler, signum, frame = pending
            pending = None
            handler(signum, frame)

    try:
        # Python delivers signal exceptions only on the main thread. Other
        # threads cannot install handlers and do not have this creation gap.
        if threading.current_thread() is threading.main_thread():
            for signum in (signal.SIGINT, signal.SIGTERM):
                handler = signal.getsignal(signum)
                if callable(handler):
                    handlers[signum] = handler
                    signal.signal(signum, defer)
        process = subprocess.Popen(args, start_new_session=True, **options)
        restore()
        replay()
        result = operation(process)
    finally:
        try:
            restore()
        finally:
            if process is not None:
                try:
                    outlived = cleanup_process_group(process)
                finally:
                    # Popen owns only its PIPE wrappers. A supplied output
                    # file remains borrowed and is closed by its original owner.
                    with ExitStack() as pipes:
                        for stream in (process.stdin, process.stdout, process.stderr):
                            if stream is not None:
                                pipes.callback(stream.close)
            # A creation failure must not silently consume an interruption.
            replay()
    return result, process.returncode, outlived


def cleanup_process_group(process):
    """Kill the owned group and reap its direct process on every exit path.

    Return whether group members outlived an already exited direct process.
    Callers must report that ownership failure even when its exit code was zero.
    Reaping and group disappearance share the original cleanup budget;
    SIGKILL delivery does not itself mean every descendant has finished exiting.
    Every caller starts the direct process with start_new_session=True.
    """
    deadline = time.monotonic() + CLEANUP_TIMEOUT
    exited = process.poll() is not None
    group_observed = False
    signal_error = None
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    except PermissionError as error:
        signal_error = error
    else:
        group_observed = True
    if not group_observed and process.poll() is None:
        # A group lookup can race with exit or fail while our unreaped direct
        # child still exists. Only this owned Child is a valid fallback target;
        # do not resend the group signal or assume permission failure means gone.
        try:
            process.kill()
        except ProcessLookupError:
            pass
        except PermissionError as error:
            if signal_error is None:
                signal_error = error
    try:
        process.wait(timeout=max(0, deadline - time.monotonic()))
    except subprocess.TimeoutExpired:
        if signal_error is not None:
            raise signal_error
        raise RuntimeError(f"process group cleanup exceeded {CLEANUP_TIMEOUT} seconds") from None
    while True:
        probe_error = None
        group_absent = False
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            group_absent = True
        except PermissionError as error:
            # Permission failure is unresolved even after direct-child reaping;
            # only ESRCH confirms that no member of the owned group remains.
            probe_error = error
        else:
            group_observed = True
        if group_absent:
            # The owner can exit normally between poll and killpg. After it
            # is reaped, ESRCH confirms the group is gone. Keep any refusal
            # when we observed the group or needed to kill a live owner.
            if signal_error is not None and (
                group_observed or (not exited and process.returncode < 0)
            ):
                raise signal_error
            return exited and group_observed
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            if signal_error is not None:
                raise signal_error
            if probe_error is not None:
                raise probe_error
            raise RuntimeError(f"process group cleanup exceeded {CLEANUP_TIMEOUT} seconds")
        time.sleep(min(0.01, remaining))
