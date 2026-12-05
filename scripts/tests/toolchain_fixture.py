"""Synthetic installed tools for CLI tests; never invokes a Rust compiler."""
from pathlib import Path
import sys


def installed_toolchain(directory, cargo_source):
    directory = Path(directory)
    binary = directory / "selected-toolchain" / "bin"
    binary.mkdir(parents=True)
    (binary.parent / "lib").mkdir()
    for tool in ("cargo", "rustc", "rustdoc", "rustfmt", "cargo-fmt", "cargo-clippy", "clippy-driver"):
        path = binary / tool
        path.write_text(f"#!{sys.executable}\n" + (cargo_source if tool == "cargo" else "pass\n"))
        path.chmod(0o700)
    rustup = directory / "rustup"
    rustup.write_text(
        f"#!{sys.executable}\n"
        "from pathlib import Path\n"
        "import os, sys\n"
        "if len(sys.argv) != 5 or sys.argv[1:3] != ['which', '--toolchain']:\n"
        "    raise SystemExit(8)\n"
        "if os.environ.get('RUSTUP_TOOLCHAIN') != sys.argv[3]:\n"
        "    raise SystemExit(8)\n"
        "if os.environ.get('EKDYS_TEST_RUSTUP_MISSING') == '1':\n"
        "    raise SystemExit(1)\n"
        "print(Path(__file__).parent / 'selected-toolchain' / 'bin' / sys.argv[4])\n"
    )
    rustup.chmod(0o700)
    return binary
