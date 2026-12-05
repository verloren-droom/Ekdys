#!/usr/bin/env python3
"""Run bounded, opt-in M1 release benchmarks using only the standard library."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
import signal
import statistics
import subprocess
import sys
import tempfile
import time

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.processes import exit_on_signal, run_process_group
from scripts.ekdys_tools.process_sampling import sample_rss
from scripts.ekdys_tools.rust_toolchain import rust_environment


PREFIX = "EKDYS_PERF_JSON "
TIMEOUTS = {"smoke": 30, "standard": 120, "stress": 180, "soak": 120}
MAX_DIAGNOSTIC_BYTES = 1_048_576


def run_command(args, env, timeout=180):
    (stdout, stderr), code, outlived = run_process_group(
        args, lambda process: process.communicate(timeout=timeout),
        cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if outlived:
        raise RuntimeError("command exited with live descendants; process group terminated")
    if code:
        raise subprocess.CalledProcessError(code, args, stdout, stderr)
    return stdout


def source_digest():
    paths = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "rust-toolchain.toml", Path(__file__).resolve(),
             ROOT / "scripts/__init__.py", ROOT / "scripts/ekdys_tools/__init__.py",
             ROOT / "scripts/ekdys_tools/processes.py", ROOT / "scripts/ekdys_tools/rust_toolchain.py",
             ROOT / "scripts/ekdys_tools/process_sampling.py", ROOT / "scripts/ekdys_tools/checksums.py",
             ROOT / "apps/ekdys-worker/build.rs",
             ROOT / "tests/support/process.rs"]
    paths.extend(ROOT / "tests/fixtures/plugins/probe-js" / name
                 for name in ("plugin.json", "plugin.js"))
    paths.extend(ROOT / "tests/fixtures/plugins/widget-js" / name
                 for name in ("plugin.json", "plugin.js"))
    for directory in ("crates", "apps"):
        paths.extend((ROOT / directory).rglob("*.rs"))
        paths.extend((ROOT / directory).rglob("Cargo.toml"))
    digest = hashlib.sha256()
    for path in sorted(paths):
        digest.update(str(path.relative_to(ROOT)).encode())
        digest.update(b"\0")
        digest.update(path.read_bytes())
        digest.update(b"\0")
    return digest.hexdigest()


def sample_tree(pid, elapsed):
    started = time.monotonic()
    if sys.platform == "darwin":
        parent, tree, count = sample_rss(pid)
        return {"elapsed_seconds": round(elapsed, 3),
                "parent_rss_kib": parent, "tree_rss_kib": tree, "processes": count,
                "sampler_backend": "macos_libproc_taskallinfo",
                "sampler_seconds": time.monotonic() - started}
    output = run_command(["ps", "-axo", "pid=,ppid=,rss="], os.environ, timeout=2)
    rows = [tuple(map(int, line.split())) for line in output.splitlines()]
    descendants = {pid}
    while True:
        extended = descendants | {p for p, parent, _ in rows if parent in descendants}
        if extended == descendants:
            break
        descendants = extended
    members = [(p, rss) for p, _, rss in rows if p in descendants]
    return {"elapsed_seconds": round(elapsed, 3),
            "parent_rss_kib": next((rss for p, rss in members if p == pid), 0),
            "tree_rss_kib": sum(rss for _, rss in members),
            "processes": len(members),
            "sampler_backend": "ps",
            "sampler_seconds": time.monotonic() - started}


def benchmark(binary, profile, env):
    return measure_command(
        [binary, "--ignored", "--exact", "execution_capacity", "--nocapture", "--test-threads=1"],
        TIMEOUTS[profile], {**env, "EKDYS_PERF_PROFILE": profile},
    )


def measure_command(command, timeout, env):
    """Measure one owned process tree; keep the same cleanup and sampling rules."""
    if not command or not 0 < timeout <= 180:
        raise ValueError("measurement requires a command and a timeout in (0, 180]")
    binary_sha256 = file_sha256(Path(command[0]))
    samples, sample_errors = [], 0
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    driver_before = resource.getrusage(resource.RUSAGE_SELF)
    started = time.monotonic()
    with tempfile.TemporaryFile(mode="w+t") as log:
        def measure(process):
            nonlocal sample_errors
            try:
                while process.poll() is None:
                    elapsed = time.monotonic() - started
                    if elapsed > timeout or os.fstat(log.fileno()).st_size > MAX_DIAGNOSTIC_BYTES:
                        raise TimeoutError("benchmark exceeded its time or diagnostic budget")
                    try:
                        sample = sample_tree(process.pid, elapsed)
                        if sample["parent_rss_kib"]:
                            samples.append(sample)
                    except (OSError, ValueError, subprocess.SubprocessError):
                        sample_errors += 1
                    time.sleep(0.25)
            except BaseException as error:
                if isinstance(error, (KeyboardInterrupt, SystemExit)):
                    raise
                return str(error)
            return None

        failure, code, outlived = run_process_group(
            command,
            measure, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT,
        )
        if failure is None:
            if outlived:
                failure = "benchmark exited with live descendants; process group terminated"
            elif (time.monotonic() - started > timeout
                  or os.fstat(log.fileno()).st_size > MAX_DIAGNOSTIC_BYTES):
                failure = "benchmark exceeded its time or diagnostic budget"
            elif sample_errors:
                failure = "benchmark resource sampling failed"
            elif not samples:
                failure = "benchmark collected no valid resource samples"
        log.seek(0)
        diagnostic = log.read(MAX_DIAGNOSTIC_BYTES)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    driver_after = resource.getrusage(resource.RUSAGE_SELF)
    cases = [json.loads(line.split(PREFIX, 1)[1]) for line in diagnostic.splitlines()
             if PREFIX in line]
    parents = [s["parent_rss_kib"] for s in samples]
    return {"exit_code": code, "failure": failure,
            "benchmark_binary_sha256": binary_sha256,
            "wall_seconds": time.monotonic() - started, "cases": cases,
            "resource_sampling": {
                "interval_seconds": 0.25, "samples": samples, "errors": sample_errors,
                "tree_rss_peak_kib": max((s["tree_rss_kib"] for s in samples), default=None),
                "parent_rss_first5_median_kib": statistics.median(parents[:5]) if parents else None,
                "parent_rss_last5_median_kib": statistics.median(parents[-5:]) if parents else None,
                "max_processes_observed": max((s["processes"] for s in samples), default=None),
                "waited_children_user_seconds": after.ru_utime - before.ru_utime,
                "waited_children_system_seconds": after.ru_stime - before.ru_stime,
                "driver_user_seconds": driver_after.ru_utime - driver_before.ru_utime,
                "driver_system_seconds": driver_after.ru_stime - driver_before.ru_stime,
                "scope": "test parent and visible descendants; sampled RSS double-counts shared pages; short workers may be missed; waited-child CPU includes ps sampling only on the ps backend; driver CPU separately includes native RSS sampling and Python orchestration"},
            "diagnostic": diagnostic}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=TIMEOUTS, default="standard")
    parser.add_argument("--workload", choices=("worker", "widget"), default="worker")
    parser.add_argument("--repeat", type=int, choices=range(1, 6), default=1)
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("current worker benchmarks require POSIX process-group cleanup")
    signal.signal(signal.SIGTERM, exit_on_signal)
    env = os.environ.copy()
    env["EKDYS_PERF_WORKLOAD"] = args.workload
    env.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
    env = rust_environment(env)
    print("Building locked Release worker and CLI benchmark...", flush=True)
    run_command([env["CARGO"], "build", "--release", "--locked", "--offline",
                 "-p", "ekdys-worker"], env)
    build = run_command([env["CARGO"], "test", "--release", "--locked", "--offline", "-p",
                     "ekdys-cli", "--test", "performance", "--no-run",
                     "--message-format=json"], env)
    artifacts = [json.loads(line) for line in build.splitlines() if line.startswith("{")]
    binaries = [a["executable"] for a in artifacts if a.get("reason") == "compiler-artifact"
                and a.get("target", {}).get("name") == "performance" and a.get("executable")]
    if len(binaries) != 1:
        raise RuntimeError("benchmark executable could not be resolved unambiguously")
    hardware = {}
    if platform.system() == "Darwin":
        for key in ("hw.model", "machdep.cpu.brand_string", "hw.memsize", "hw.logicalcpu"):
            hardware[key] = run_command(["sysctl", "-n", key], env).strip()
    report = {"schema_version": 1, "started_utc": datetime.now(timezone.utc).isoformat(),
              "profile": args.profile, "workload": args.workload, "repeat": args.repeat,
              "environment": {"os": platform.platform(), "machine": platform.machine(),
                              "logical_cpus": os.cpu_count(), "hardware": hardware,
                              "rust": run_command([env["RUSTC"], "--version", "--verbose"], env).strip(),
                              "cargo": run_command([env["CARGO"], "--version"], env).strip(),
                              "rust_toolchain": env["RUSTUP_TOOLCHAIN"],
                              "python": platform.python_version()},
              "source_sha256": source_digest(),
              "commit": run_command(["git", "rev-parse", "HEAD"], env).strip(),
              "dirty_worktree": bool(run_command(["git", "status", "--porcelain"], env)),
              "scope": "synthetic local worker calls, not business throughput or production sandbox qualification",
              "runs": []}
    for index in range(args.repeat):
        print(f"Running {args.workload}/{args.profile} {index + 1}/{args.repeat}...", flush=True)
        result = benchmark(binaries[0], args.profile, env)
        report["runs"].append(result)
        for case in result["cases"]:
            print(f"{case['scenario']} c={case['concurrency']}: "
                  f"{case['goodput_per_second']:.1f} good calls/s; "
                  f"ok={case['success']} rejected={case['load']['admission_rejected']} "
                  f"errors={case['started'] - case['success']}", flush=True)
        if result["exit_code"] or result["failure"] or not result["cases"]:
            print(result["diagnostic"], flush=True)
            break
    directory = ROOT / ".cache/performance"
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%S%fZ')}-{args.workload}-{args.profile}.json"
    path.write_text(json.dumps(report, indent=2) + "\n")
    print(f"Report: {path.relative_to(ROOT)}", flush=True)
    return int(any(r["exit_code"] or r["failure"] or not r["cases"] for r in report["runs"]))


if __name__ == "__main__":
    raise SystemExit(main())
