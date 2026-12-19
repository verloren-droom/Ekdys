#!/usr/bin/env python3
"""Run the local workspace checks after installing the locked dependencies."""
import argparse
import os
import signal
import subprocess
import sys
import time

from scripts import ROOT
from scripts.ekdys_tools.processes import exit_on_signal, run_process_group
from scripts.ekdys_tools.rust_toolchain import rust_environment


CHECK_TIMEOUT_SECONDS = 180
RUST_TEST_BUILD_TIMEOUT_SECONDS = 600


def run_command(command, env, timeout=CHECK_TIMEOUT_SECONDS, *, alongside=None):
    if os.name != "posix":
        raise RuntimeError("Workspace checks require POSIX process-group cleanup")
    print("+ " + " ".join(command), flush=True)
    deadline = time.monotonic() + timeout

    def wait(process):
        if alongside:
            run_command(alongside, env, timeout=max(0, deadline - time.monotonic()))
        process.wait(timeout=max(0, deadline - time.monotonic()))

    try:
        _, code, outlived = run_process_group(command, wait, cwd=ROOT, env=env)
    except subprocess.TimeoutExpired:
        raise RuntimeError(f"check exceeded {timeout} seconds") from None
    if outlived:
        raise RuntimeError(f"check exited with live descendants (exit code {code}); process group terminated")
    if code:
        raise RuntimeError(f"check failed with exit code {code}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    signal.signal(signal.SIGTERM, exit_on_signal)
    env = os.environ.copy()
    env.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
    try:
        env = rust_environment(env)
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(str(error), file=sys.stderr)
        return 1
    rust_tests = [env["CARGO"], "test", "--workspace", "--locked", "--offline"]
    prepare_rust_tests = [*rust_tests, "--no-run"]
    commands = [
        [env["CARGO"], "fmt", "--all", "--check"],
        # Rust integration tests embed the generated TypeScript fixtures.
        ["npm", "--prefix", "sdk/ts", "run", "build:fixtures"],
        ["npm", "--prefix", "sdk/ts", "run", "test:built"],
        ["node", "--test", "apps/ekdys-client/tool/localize.test.mjs"],
        [sys.executable, "-m", "scripts.ekdys_tools.client_localization", "--check"],
        [env["CARGO"], "clippy", "--workspace", "--all-targets", "--locked", "--offline", "--", "-D", "warnings"],
        ["node", "plugins/build.mjs"],
        [sys.executable, "-W", "error::ResourceWarning", "-m", "unittest", "discover",
         "-s", "plugins/chat-ts/test/integration"],
        # Process integration tests launch the installed-layout worker binary.
        # Build it from these same sources before testing, never from old cache.
        [env["CARGO"], "build", "--workspace", "--locked", "--offline"],
        # Give compilation and the complete Rust suite separate deadlines.
        prepare_rust_tests,
        rust_tests,
        [sys.executable, "-W", "error::ResourceWarning", "-m", "unittest", "discover", "-s", "scripts/tests", "-t", "."],
        [env["CARGO"], "run", "--locked", "--offline", "-p", "ekdys-cli", "--"],
        [env["CARGO"], "run", "--locked", "--offline", "-p", "ekdys-cli", "--", "fixture",
         str(ROOT / "tests/fixtures/plugins/probe-js")],
        [env["CARGO"], "run", "--locked", "--offline", "-p", "ekdys-cli", "--", "fixture",
         str(ROOT / "tests/fixtures/plugins/probe-ts")],
        [env["CARGO"], "run", "--locked", "--offline", "-p", "ekdys-cli", "--", "widget-fixture",
         str(ROOT / "tests/fixtures/plugins/widget-js")],
        [env["CARGO"], "run", "--locked", "--offline", "-p", "ekdys-cli", "--", "widget-fixture",
         str(ROOT / "tests/fixtures/plugins/widget-ts")],
        [sys.executable, "-m", "scripts.checks.docs"],
    ]
    try:
        for command in commands:
            if command is prepare_rust_tests:
                run_command(command, env, timeout=RUST_TEST_BUILD_TIMEOUT_SECONDS)
            elif command is rust_tests:
                # The compiled suites and rustdoc use independent processes.
                # Both must finish within the original shared execution budget.
                run_command([*command, "--tests"], env, alongside=[*command, "--doc"])
            else:
                run_command(command, env)
    except (OSError, RuntimeError) as error:
        print(str(error), file=sys.stderr)
        return 1
    print("Workspace checks passed for Rust, the TypeScript SDK, plugin builds, CLI fixtures, tool tests, LAN TLS, and documentation.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
