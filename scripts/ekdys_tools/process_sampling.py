"""Bounded macOS process-tree RSS snapshots without spawning a sampler process.

The fixed LP64 declarations follow Apple's public libproc.h and sys/proc_info.h
(`proc_bsdinfo`, `proc_taskinfo`, `proc_taskallinfo`). This is a sequence of
snapshots, like ps, rather than an atomic tree snapshot. Exited short children
may be absent; denied, truncated or inconsistent observations raise an error.
"""

import ctypes
from dataclasses import dataclass
import errno
import os
import sys


MAX_CHILDREN = 256
MAX_PROCESSES = 1024
PROC_PIDTASKALLINFO = 2


class _BsdInfo(ctypes.Structure):
    _fields_ = [
        (name, ctypes.c_uint32) for name in (
            "pbi_flags", "pbi_status", "pbi_xstatus", "pbi_pid", "pbi_ppid",
            "pbi_uid", "pbi_gid", "pbi_ruid", "pbi_rgid", "pbi_svuid",
            "pbi_svgid", "rfu_1",
        )
    ] + [
        ("pbi_comm", ctypes.c_char * 16), ("pbi_name", ctypes.c_char * 32),
    ] + [
        (name, ctypes.c_uint32) for name in (
            "pbi_nfiles", "pbi_pgid", "pbi_pjobc", "e_tdev", "e_tpgid",
        )
    ] + [
        ("pbi_nice", ctypes.c_int32),
        ("pbi_start_tvsec", ctypes.c_uint64),
        ("pbi_start_tvusec", ctypes.c_uint64),
    ]


class _TaskInfo(ctypes.Structure):
    _fields_ = [
        (name, ctypes.c_uint64) for name in (
            "pti_virtual_size", "pti_resident_size", "pti_total_user",
            "pti_total_system", "pti_threads_user", "pti_threads_system",
        )
    ] + [
        (name, ctypes.c_int32) for name in (
            "pti_policy", "pti_faults", "pti_pageins", "pti_cow_faults",
            "pti_messages_sent", "pti_messages_received", "pti_syscalls_mach",
            "pti_syscalls_unix", "pti_csw", "pti_threadnum", "pti_numrunning",
            "pti_priority",
        )
    ]


class _TaskAllInfo(ctypes.Structure):
    _fields_ = [("pbsd", _BsdInfo), ("ptinfo", _TaskInfo)]


def _validate_abi():
    if ctypes.sizeof(ctypes.c_void_p) != 8 or ctypes.sizeof(ctypes.c_int) != 4:
        raise ValueError("process sampler requires the macOS LP64 ABI")
    expected = (
        (ctypes.sizeof(_BsdInfo), 136), (ctypes.sizeof(_TaskInfo), 96),
        (ctypes.sizeof(_TaskAllInfo), 232), (_BsdInfo.pbi_pid.offset, 12),
        (_BsdInfo.pbi_ppid.offset, 16), (_BsdInfo.pbi_start_tvsec.offset, 120),
        (_BsdInfo.pbi_start_tvusec.offset, 128),
        (_TaskAllInfo.ptinfo.offset + _TaskInfo.pti_resident_size.offset, 144),
    )
    if any(actual != required for actual, required in expected):
        raise ValueError("process sampler native structure layout differs from Apple LP64 ABI")


@dataclass(frozen=True)
class _Snapshot:
    pid: int
    parent: int
    seconds: int
    microseconds: int
    rss_bytes: int

    @property
    def identity(self):
        return self.pid, self.parent, self.seconds, self.microseconds


class _Native:
    def __init__(self):
        if sys.platform != "darwin":
            raise ValueError("native process sampler requires macOS")
        _validate_abi()
        self.library = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        self.library.proc_pidinfo.argtypes = [
            ctypes.c_int, ctypes.c_int, ctypes.c_uint64, ctypes.c_void_p, ctypes.c_int,
        ]
        self.library.proc_pidinfo.restype = ctypes.c_int
        self.library.proc_listchildpids.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
        self.library.proc_listchildpids.restype = ctypes.c_int
        # Exercise the selected ABI once before accepting any measured tree.
        # Identity and RSS sanity supplement exact return-size validation.
        own = self.snapshot(os.getpid())
        if own is None or own.parent != os.getppid() or own.rss_bytes == 0:
            raise ValueError("process sampler native ABI self-check failed")

    def snapshot(self, pid):
        record = _TaskAllInfo()
        size = ctypes.sizeof(record)
        ctypes.set_errno(0)
        returned = self.library.proc_pidinfo(
            pid, PROC_PIDTASKALLINFO, 0, ctypes.byref(record), size,
        )
        code = ctypes.get_errno()
        if returned == 0 and code == errno.ESRCH:
            return None
        if returned != size:
            raise OSError(code or errno.EIO, "process sampler task snapshot unavailable or truncated")
        bsd = record.pbsd
        if (bsd.pbi_pid != pid or not bsd.pbi_start_tvsec
                or bsd.pbi_start_tvusec >= 1_000_000):
            raise ValueError("process sampler task identity is invalid")
        return _Snapshot(pid, int(bsd.pbi_ppid), int(bsd.pbi_start_tvsec),
                         int(bsd.pbi_start_tvusec), int(record.ptinfo.pti_resident_size))

    def children(self, pid):
        buffer = (ctypes.c_int * MAX_CHILDREN)()
        ctypes.set_errno(0)
        # Unlike proc_listpids, proc_listchildpids returns a PID count, not bytes.
        returned = self.library.proc_listchildpids(pid, buffer, ctypes.sizeof(buffer))
        code = ctypes.get_errno()
        if returned < 0 or (returned == 0 and code):
            raise OSError(code or errno.EIO, "process sampler child enumeration failed")
        if returned >= MAX_CHILDREN:
            raise ValueError("process sampler direct-child capacity reached")
        result = list(buffer[:returned])
        if any(child <= 0 for child in result) or len(set(result)) != len(result):
            raise ValueError("process sampler child enumeration is inconsistent")
        return result


_native = None


def _tree(native, pid):
    root = native.snapshot(pid)
    if root is None:
        return 0, 0, 0
    ordered = [root]
    seen = {pid}
    missing = set()
    index = 0
    while index < len(ordered):
        owner = ordered[index]
        index += 1
        try:
            children = native.children(owner.pid)
        except ProcessLookupError:
            if native.snapshot(owner.pid) is not None:
                raise
            missing.add(owner.pid)
            continue
        after = native.snapshot(owner.pid)
        if after is None:
            missing.add(owner.pid)
            continue
        if after.identity != owner.identity:
            raise ValueError("process sampler parent identity changed during enumeration")
        for child in children:
            if child in seen:
                raise ValueError("process sampler tree contains a repeated identity")
            seen.add(child)
            if len(seen) > MAX_PROCESSES:
                raise ValueError("process sampler process-tree capacity reached")
            record = native.snapshot(child)
            if record is None:
                continue
            if record.parent != owner.pid:
                raise ValueError("process sampler child changed parent during enumeration")
            ordered.append(record)
    # Each queried member must still have the same identity at the final
    # observation. A vanished ancestor excludes its now-unprovable branch.
    live = set()
    parent_rss = tree_rss = 0
    for previous in ordered:
        current = native.snapshot(previous.pid)
        if current is None:
            continue
        if current.identity != previous.identity:
            raise ValueError("process sampler task identity changed before aggregation")
        if previous.pid in missing or (previous.pid != pid and previous.parent not in live):
            continue
        live.add(previous.pid)
        rss_kib = previous.rss_bytes // 1024
        tree_rss += rss_kib
        if previous.pid == pid:
            parent_rss = rss_kib
    return parent_rss, tree_rss, len(live)


def sample_rss(pid):
    """Return parent KiB, visible tree KiB and count; no resource owner changes."""
    if type(pid) is not int or not 0 < pid <= 2_147_483_647:
        raise ValueError("process sampler requires a positive native PID")
    global _native
    if _native is None:
        _native = _Native()
    return _tree(_native, pid)
