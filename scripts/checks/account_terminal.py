"""Build and verify the real local account/controlling-terminal journey."""
import argparse
import json
import os
import sys

from scripts import ROOT
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import cargo_target_dir, rust_environment

TEST = "accounts::devices::remote::terminal::actual_private_terminal_accounts_reject_revoke_rotate_and_recover"


def run(command, environment, timeout):
    _, code, outlived = run_process_group(command, lambda child: child.wait(timeout=timeout),
                                         cwd=ROOT, env=environment)
    if code or outlived:
        raise RuntimeError("account terminal check failed or left live descendants")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    if os.name != "posix" or not hasattr(os, "login_tty"):
        parser.error("a Unix controlling terminal fixture is required")
    environment = rust_environment(os.environ.copy())
    environment.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
    environment.update(CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="1")
    target = cargo_target_dir(environment)
    # Same invocation/toolchain/target builds both production binaries and the
    # integration executable. An arbitrary external CLI path is never trusted.
    run([environment["CARGO"], "build", "-p", "ekdys-cli", "-p", "ekdys-server",
         "--locked", "--offline"], environment, 180)
    # Cargo test may unify development features and replace the server binary.
    # Finish that build before recording the actual programs used by the test.
    run([environment["CARGO"], "test", "-p", "ekdys-server", "--test", "startup",
         "--no-run", "--locked", "--offline"], environment, 180)
    programs = {name: target / "debug" / name for name in ("ekdys-cli", "ekdys-server")}
    digests = {name: file_sha256(path) for name, path in programs.items()}
    environment["EKDYS_TEST_CLI"] = str(programs["ekdys-cli"])
    run([environment["CARGO"], "test", "-p", "ekdys-server", "--test", "startup", TEST,
         "--locked", "--offline", "--", "--ignored", "--exact", "--nocapture", "--test-threads=1"],
        environment, 180)
    if any(file_sha256(programs[name]) != digest for name, digest in digests.items()):
        raise RuntimeError("selected production executable changed during account check")
    print(json.dumps({"passed": True, "scenarios": 18, "binaries_sha256": digests,
                      "scope": "synthetic identities, Unix controlling PTY, 127.0.0.1, original account directory; no public admission qualification"}))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
