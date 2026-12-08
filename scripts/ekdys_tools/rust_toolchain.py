"""Resolve the repository's installed Rust toolchain without changing user defaults."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

from scripts import ROOT
from scripts.ekdys_tools.processes import run_process_group


def _tool_path(rustup, channel, tool, environment):
    (output, _diagnostic), code, outlived = run_process_group(
        [rustup, "which", "--toolchain", channel, tool],
        lambda process: process.communicate(timeout=10),
        cwd=ROOT, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    if outlived:
        raise RuntimeError("Rust toolchain lookup left live descendants")
    if code:
        raise RuntimeError(
            f"Rust toolchain {channel} lookup for {tool} failed with exit code {code}; "
            "prepare the pinned rust-toolchain.toml before running checks"
        )
    path = Path(output.strip())
    if not path.is_absolute() or not path.is_file() or not os.access(path, os.X_OK):
        raise RuntimeError(f"Rust toolchain {channel} returned an invalid {tool} executable")
    return path


def cargo_target_dir(environment):
    """Locate artifacts from Cargo commands run at the workspace root."""
    return ROOT / environment.get("CARGO_TARGET_DIR", "target")


def cargo_executable(output, name, *, test):
    """Select exactly one binary reported by the current Cargo invocation."""
    paths = []
    for line in output.splitlines():
        if line.startswith("{"):
            item = json.loads(line)
            if (item.get("reason") == "compiler-artifact"
                    and item.get("target", {}).get("name") == name
                    and item.get("profile", {}).get("test") is test
                    and item.get("executable")):
                paths.append(item["executable"])
    if len(paths) != 1:
        raise RuntimeError(f"cannot resolve one Cargo executable for {name}")
    return paths[0]


def pinned_channel():
    """Read the exact stable toolchain required by the repository."""
    try:
        with (ROOT / "rust-toolchain.toml").open("rb") as source:
            toolchain = tomllib.load(source).get("toolchain")
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise RuntimeError("cannot read a valid rust-toolchain.toml") from error
    channel = toolchain.get("channel") if isinstance(toolchain, dict) else None
    if not isinstance(channel, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", channel):
        raise RuntimeError("rust-toolchain.toml must pin an exact stable Rust version")
    return channel


def rust_environment(environment):
    """Return a private environment that gives every child the same exact tools."""
    if os.name != "posix":
        raise RuntimeError("Rust checks currently require POSIX process-group cleanup")
    channel = pinned_channel()
    selected = environment.copy()
    rustup = shutil.which("rustup", path=selected.get("PATH", ""))
    if rustup is None:
        raise RuntimeError("rustup is required to resolve the pinned Rust toolchain")
    selected["RUSTUP_TOOLCHAIN"] = channel
    cargo = _tool_path(rustup, channel, "cargo", selected)
    rustc = _tool_path(rustup, channel, "rustc", selected)
    if cargo.parent != rustc.parent:
        raise RuntimeError("Rust toolchain cargo and rustc must use the same bin directory")
    # Cargo discovers fmt/clippy as external subcommands. Require their exact
    # toolchain copies before preserving the rest of the caller's PATH.
    for tool in ("rustdoc", "rustfmt", "cargo-fmt", "cargo-clippy", "clippy-driver"):
        path = cargo.with_name(tool)
        if not path.is_file() or not os.access(path, os.X_OK):
            raise RuntimeError(f"Rust toolchain {channel} is missing {tool}")
    selected["CARGO"] = str(cargo)
    selected["RUSTC"] = str(rustc)
    selected["RUSTDOC"] = str(cargo.with_name("rustdoc"))
    selected["RUSTFMT"] = str(cargo.with_name("rustfmt"))
    # Match rustup 1.29.3's Toolchain::set_ldpath for direct tool execution:
    # https://github.com/rust-lang/rustup/blob/1.29.3/src/toolchain.rs
    # macOS uses the fallback variable so install paths still take precedence.
    library_path = cargo.parent.parent / "lib"
    if not library_path.is_dir():
        raise RuntimeError(f"Rust toolchain {channel} is missing its runtime library directory")
    loader = "DYLD_FALLBACK_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    inherited = selected.get(loader, "")
    libraries = [str(library_path)]
    if sys.platform == "darwin" and not inherited:
        if "HOME" in selected:
            libraries.append(str(Path(selected["HOME"]) / "lib"))
        libraries.extend(("/usr/local/lib", "/usr/lib"))
    if inherited:
        libraries.extend(inherited.split(os.pathsep))
    selected[loader] = os.pathsep.join(libraries)
    selected["PATH"] = str(cargo.parent) + os.pathsep + selected.get("PATH", "")
    return selected
