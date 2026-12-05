#!/usr/bin/env python3
"""Measure the implemented non-GUI reference paths, sequentially and without retries."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess

from scripts import ROOT
from scripts.benchmarks.execution import TIMEOUTS, measure_command, run_command, source_digest
from scripts.ekdys_tools.processes import exit_on_signal
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.sqlcipher import storage_environment
from scripts.ekdys_tools.rust_toolchain import rust_environment


MIXED = "net::tests::data_tests::load_tests::mixed_load_tests::authenticated_wss_mixed_data_"
INITIALIZATION = "net::tests::data_tests::initialization_tests::independent_initializations_keep_first_samples_and_all_failures"


def consumer_sources(environment):
    return {
        name: file_sha256(ROOT / name)
        for name in run_command(["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"], environment).split("\0")
        if name and not name.endswith(".md") and (ROOT / name).is_file()
    }


def executable(output, name):
    artifacts = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
    paths = [a["executable"] for a in artifacts if a.get("reason") == "compiler-artifact"
             and a.get("target", {}).get("name") == name and a.get("profile", {}).get("test")
             and a.get("executable")]
    if len(paths) != 1:
        raise RuntimeError(f"cannot resolve one exact test executable for {name}")
    return paths[0]


def scenarios(repeat):
    for workload in ("worker", "widget"):
        for profile in ("standard", "stress", "soak"):
            for index in range(1, repeat + 1):
                yield {"kind": "execution", "workload": workload, "profile": profile, "run": index}
    for profile in ("standard", "soak", "stress"):
        for index in range(1, repeat + 1):
            yield {"kind": "mixed", "profile": profile, "run": index}
    for kind in ("initialization", "network", "peers"):
        yield {"kind": kind}


def invocation(scenario, binaries, environment):
    env = environment.copy()
    # Qualification never inherits opt-in diagnostic instrumentation.
    for name in ("EKDYS_TEST_REQUEST_TRACE", "EKDYS_TEST_CLIENT_TIMING"):
        env.pop(name, None)
    kind = scenario["kind"]
    if kind == "execution":
        env.update(EKDYS_PERF_PROFILE=scenario["profile"], EKDYS_PERF_WORKLOAD=scenario["workload"])
        return [binaries["performance"], "--ignored", "--exact", "execution_capacity", "--nocapture", "--test-threads=1"], TIMEOUTS[scenario["profile"]], env
    if kind == "peers":
        return [binaries["peers"], "--nocapture", "--test-threads=1"], 120, env
    command = [binaries["ekdys_server"], "--nocapture", "--test-threads=1"]
    if kind == "mixed":
        command += ["--ignored", "--exact", MIXED + scenario["profile"] + "_load"]
    elif kind == "initialization":
        command += ["--ignored", "--exact", INITIALIZATION]
    else:
        command += ["net::"]
    return command, 120, env


def observations(diagnostic):
    markers = ("mixed_data_load_observation ", "initialization_observation ", "EKDYS_ADMISSION_JSON ")
    return [json.loads(line.split(marker, 1)[1]) for line in diagnostic.splitlines()
            for marker in markers if marker in line]


def stage_failure(scenario, result):
    if result["failure"]:
        return result["failure"]
    if result["exit_code"] != 0:
        return f"test process exited with code {result['exit_code']}"
    if not re.search(r"test result: ok\. [1-9][0-9]* passed;", result["diagnostic"]):
        return "missing nonempty successful test result"
    if scenario["kind"] == "execution" and not result["cases"]:
        return "missing execution report"
    if scenario["kind"] == "mixed" and not any(o.get("stage") == "shutdown" for o in result["observations"]):
        return "missing mixed recovery and shutdown report"
    if scenario["kind"] == "initialization":
        attempts = [o for o in result["observations"] if "attempt" in o]
        completed = [o for o in result["observations"] if o.get("stage") == "complete"]
        if ([o["attempt"] for o in attempts] != list(range(1, 17))
                or any(o.get("planned_attempts") != 16 or o.get("passed") is not True for o in attempts)
                or len(completed) != 1 or completed[0].get("observed_attempts") != 16
                or completed[0].get("planned_attempts") != 16 or completed[0].get("passed") is not True):
            return "missing or failed independent initialization observations"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlcipher-prefix", type=Path, required=True)
    parser.add_argument("--repeat", type=int, choices=range(1, 6), default=3)
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("current reference paths require POSIX cleanup and native storage")
    signal.signal(signal.SIGTERM, exit_on_signal)
    directory = ROOT / ".cache/performance"
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / (datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ") + "-capacity.json")
    plan = list(scenarios(args.repeat))
    report = {"schema_version": 1, "started_utc": datetime.now(timezone.utc).isoformat(),
              "source_sha256": source_digest(),
              "driver_sha256": file_sha256(Path(__file__)),
              "environment": {"os": platform.platform(), "machine": platform.machine(), "logical_cpus": os.cpu_count()},
              "plan": plan, "runs": [], "builds": [], "failure": None,
              "scope": "implemented synthetic non-GUI reference paths; real verified loopback TLS, SQLCipher, Host and workers; macOS first-party only; not GUI, physical NAS, public network, full P2P, remote accounts or release qualification"}

    def save():
        path.write_text(json.dumps(report, indent=2) + "\n")

    try:
        env = rust_environment(os.environ)
        env.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
        env.setdefault("CARGO_BUILD_JOBS", "1")
        native, report["native"] = storage_environment(args.sqlcipher_prefix.resolve())
        env.update(native)
        report["environment"]["rust"] = run_command([env["RUSTC"], "--version", "--verbose"], env).strip()
        report["environment"]["node"] = run_command(["node", "--version"], env).strip()
        report["consumer_sources"] = consumer_sources(env)
        common = ["--release", "--locked", "--offline"]

        def build(arguments, name=None):
            command = [env["CARGO"], *arguments, *common, "--message-format=json"]
            print("Building " + " ".join(arguments), flush=True)
            # Native Release test linking is preparation, separate from each
            # measured 30/120/180s stage and the unchanged original check plans.
            output = run_command(command, env, timeout=360)
            report["builds"].append({"command": command, "output_sha256": hashlib.sha256(output.encode()).hexdigest()})
            save()
            return executable(output, name) if name else None

        build(["build", "-p", "ekdys-worker", "-p", "ekdys-cli"])
        binaries = {"performance": build(["test", "-p", "ekdys-cli", "--test", "performance", "--no-run"], "performance"),
                    "peers": build(["test", "-p", "ekdys-cli", "--test", "peers", "--no-run"], "peers"),
                    "ekdys_server": build(["test", "-p", "ekdys-server", "--features", "sqlcipher", "--lib", "--no-run",
                                           "--target-dir", str(ROOT / "target/product-storage")], "ekdys_server")}
        worker = ROOT / "target/release/ekdys-worker"
        env["EKDYS_STORAGE_TEST_WORKER"] = str(worker)
        report["worker_sha256"] = file_sha256(worker)
        for scenario in plan:
            command, timeout, selected = invocation(scenario, binaries, env)
            print("Measuring " + json.dumps(scenario), flush=True)
            try:
                result = measure_command(command, timeout, selected)
                result["observations"] = observations(result["diagnostic"])
                result["failure"] = stage_failure(scenario, result)
            except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                result = {"failure": str(error), "exit_code": None}
            report["runs"].append({"scenario": scenario, "command": command, "timeout_seconds": timeout, **result})
            save()
            print(f"exit={result['exit_code']} failure={result['failure']}", flush=True)
        report["source_sha256_after"] = source_digest()
        if report["source_sha256_after"] != report["source_sha256"]:
            report["failure"] = "measured sources changed during the matrix"
        if file_sha256(Path(__file__)) != report["driver_sha256"]:
            report["failure"] = "measurement driver changed during the matrix"
        current_consumers = consumer_sources(env)
        if current_consumers != report["consumer_sources"]:
            report["failure"] = "measured consumer sources changed during the matrix"
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        report["failure"] = str(error)
        if isinstance(error, (subprocess.CalledProcessError, subprocess.TimeoutExpired)):
            def diagnostic(value):
                return value.decode(errors="replace") if isinstance(value, bytes) else (value or "")
            report["build_diagnostic"] = diagnostic(error.stdout)[-32768:] + diagnostic(error.stderr)[-32768:]
    finally:
        save()
        print(f"Report: {path.relative_to(ROOT)}", flush=True)
    return int(bool(report["failure"] or len(report["runs"]) != len(plan)
                    or any(r["exit_code"] != 0 or r["failure"] for r in report["runs"])))


if __name__ == "__main__":
    raise SystemExit(main())
