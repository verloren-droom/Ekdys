"""Prepare the pinned Rust toolchain and locked dependencies on CI runners."""
import argparse
import os
from scripts import ROOT
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import pinned_channel



def run(command, environment):
    _, code, outlived = run_process_group(command, lambda p: p.wait(timeout=600),
                                         cwd=ROOT, env=environment)
    if code or outlived:
        raise RuntimeError("CI preparation failed or left live descendants")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust-only", action="store_true")
    args = parser.parse_args()
    try:
        version = pinned_channel()
    except RuntimeError as error:
        parser.error(str(error))
    environment = {**os.environ, "RUSTUP_TOOLCHAIN": version}
    run(["rustup", "toolchain", "install", version, "--profile", "minimal",
         "--component", "rustfmt,clippy"], environment)
    run(["rustup", "run", version, "cargo", "fetch", "--locked"], environment)
    if not args.rust_only:
        run(["npm", "--prefix", "sdk/ts", "ci", "--ignore-scripts"], environment)


if __name__ == "__main__":
    main()
