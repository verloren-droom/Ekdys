"""Prepare the exact tools used by this chat fixture, without scanning old Cargo outputs."""
from pathlib import Path
import subprocess

from scripts import ROOT
from scripts.ekdys_tools.apple_account import account_probe_command
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import cargo_executable
from scripts.ekdys_tools.sqlcipher import storage_environment

DEFAULT_SQLCIPHER = ROOT / ".cache/storage-native/install"


def _build(command, *, env=None, capture=False):
    (output, _), status, outlived = run_process_group(
        command, lambda child: child.communicate(timeout=600), cwd=ROOT, env=env,
        stdout=subprocess.PIPE if capture else None, text=True,
    )
    if status or outlived:
        raise RuntimeError(f"chat fixture build failed: {command[0]} (exit {status})")
    return output


def build_service(node, prefix, *, accounts):
    environment, _ = storage_environment(prefix or DEFAULT_SQLCIPHER)
    environment.setdefault("CARGO_INCREMENTAL", "0")
    target = ROOT / environment.get("CARGO_TARGET_DIR", "target/product-storage")
    _build([node, "plugins/build.mjs", "chat-ts"])
    cargo = environment["CARGO"]
    common = ["--target-dir", target, "--locked", "--offline"]
    if not accounts:
        _build([cargo, "build", *common, "-p", "ekdys-worker", "-p", "ekdys-server",
                "--features", "ekdys-server/sqlcipher"], env=environment)
        return target / "debug", None
    # The native journey includes real CLI launches, chat and concurrent
    # administration under the same startup deadline as the installed client.
    common.append("--release")
    _build([cargo, "build", *common, "-p", "ekdys-worker", "-p", "ekdys-cli"], env=environment)
    # Cargo prepares the server for the integration test in the same target.
    result = _build([cargo, "test", *common, "-p", "ekdys-server", "--features", "sqlcipher",
                     "--test", "startup", "--no-run", "--message-format=json-render-diagnostics"],
                    env=environment, capture=True)
    return target / "release", Path(cargo_executable(result, "startup", test=True))


def build_probe(directory):
    output = directory / "account-probe"
    source = Path(__file__).with_name("macos_acceptance.swift")
    _build(account_probe_command(output, extra_sources=[source], defines=["EKDYS_CHAT_ACCEPTANCE"]))
    return output
