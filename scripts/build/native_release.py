"""Build an unsigned native candidate, including an explicitly trusted static SQLCipher backend."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import traceback

from scripts import ROOT
from scripts.release import native as native_release
from scripts.build import sqlcipher as prepare_sqlcipher
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.sqlcipher import storage_environment
from scripts.ekdys_tools.processes import run_process_group
from scripts.ekdys_tools.rust_toolchain import rust_environment


def build(args):
    if not re.fullmatch(r"[1-9][0-9]{0,19}", args.sequence) or int(args.sequence) > 2**64 - 1:
        raise prepare_sqlcipher.NativeBuildError("native_sequence_invalid", "select", "Build sequence must be 1..u64 maximum.")
    if args.output.exists() or args.output.is_symlink():
        raise prepare_sqlcipher.NativeBuildError("native_output_exists", "select", "Candidate output must be new; existing candidates are retained.")
    with (ROOT / "apps/ekdys-server/Cargo.toml").open("rb") as manifest:
        server_package_id = tomllib.load(manifest)["package"]["metadata"]["ekdys"]["package-id"]
    receipt = getattr(args, "native_receipt", None)
    if receipt is not None:
        if any(value is not None for value in (args.sqlcipher_prefix,
                args.native_library_sha256, args.native_header_sha256)):
            raise prepare_sqlcipher.NativeBuildError("native_input_conflict", "select", "Native receipt and independent prefix selections are mutually exclusive.")
        prefix, inputs = prepare_sqlcipher.load_receipt(receipt)
        environment, actual = storage_environment(prefix)
        if actual != inputs:
            raise prepare_sqlcipher.NativeBuildError("native_input_mismatch", "before_build", "Native SQLCipher receipt input mismatch.")
    elif args.sqlcipher_prefix is not None:
        for value in (args.native_library_sha256, args.native_header_sha256):
            if value is None or re.fullmatch(r"[0-9a-f]{64}", value) is None:
                raise prepare_sqlcipher.NativeBuildError("native_digest_required", "select", "Independent native library and header SHA-256 selections required.")
        environment, inputs = storage_environment(args.sqlcipher_prefix)
        expected = dict(native_library=args.native_library_sha256, native_header=args.native_header_sha256)
        if inputs != expected:
            raise prepare_sqlcipher.NativeBuildError("native_input_mismatch", "before_build", "Native SQLCipher input mismatch.")
    else:
        if args.native_library_sha256 is not None or args.native_header_sha256 is not None:
            raise prepare_sqlcipher.NativeBuildError("native_prefix_required", "select", "Native selections require a SQLCipher prefix.")
        environment = rust_environment(os.environ.copy())
        inputs = {}
    sqlcipher = receipt is not None or args.sqlcipher_prefix is not None
    environment.update(CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="1")
    environment.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
    target = args.target_dir.absolute()
    command = [environment["CARGO"], "build", "--workspace", "--release", "--locked", "--offline",
               "--target-dir", str(target)]
    if sqlcipher:
        command.extend(("--features", "ekdys-server/sqlcipher"))
    try:
        _, code, outlived = run_process_group(command, lambda p: p.wait(timeout=600), cwd=ROOT, env=environment)
    except subprocess.TimeoutExpired as error:
        raise prepare_sqlcipher.NativeBuildError("native_build_timeout", "cargo",
            "Cargo exceeded its 600-second build deadline; no candidate is prepared.", timeout_seconds=600) from error
    if code or outlived:
        raise prepare_sqlcipher.NativeBuildError(
            "native_build_descendants" if outlived else "native_build_failed", "cargo",
            "Native release build failed; inspect preceding Cargo diagnostics. No candidate is prepared.",
            exit_code=code, descendants_outlived=outlived)
    if sqlcipher:
        if receipt is not None:
            _, after = prepare_sqlcipher.load_receipt(receipt)
        else:
            _, after = storage_environment(args.sqlcipher_prefix)
        if after != inputs:
            raise prepare_sqlcipher.NativeBuildError("native_input_changed", "after_build", "Native SQLCipher inputs changed during build.")
    # This existing builder checks actual CLI/server target/flavor agreement,
    # native linkage, exact file bounds and copy stability before publication.
    native_release.prepare(target / "release", args.output, args.sequence,
                           expected_flavor=("sqlcipher" if sqlcipher else "reference"))
    record = json.loads(native_release.read(args.output / "release.json", 4096))
    expected_flavor = "sqlcipher" if sqlcipher else "reference"
    if record["flavor"] != expected_flavor:
        raise prepare_sqlcipher.NativeBuildError("native_flavor_mismatch", "candidate", "Actual build flavor differs from requested native release.")
    print(json.dumps(dict(built=True, signed=False, flavor=record["flavor"], target=record["target"],
                          server_package_id=server_package_id,
                          native_inputs_sha256=inputs,
                          candidate=file_sha256(args.output / "release.json"))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new unsigned candidate directory")
    parser.add_argument("--sequence", required=True)
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target/native-release")
    parser.add_argument("--sqlcipher-prefix", type=Path, help="explicit prepared official static SQLCipher prefix")
    parser.add_argument("--native-receipt", type=Path, help="trusted local receipt from scripts.build.sqlcipher")
    parser.add_argument("--native-library-sha256", help="independently verified libsqlcipher.a hash")
    parser.add_argument("--native-header-sha256", help="independently verified sqlite3.h hash")
    args = parser.parse_args()
    try:
        build(args)
    except prepare_sqlcipher.NativeBuildError as error:
        if error.__cause__ is not None:
            traceback.print_exc()
        parser.exit(1, str(error) + "\n")
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        traceback.print_exc()
        diagnostic = prepare_sqlcipher.NativeBuildError("native_candidate_failed", "candidate",
            "Candidate build or validation failed; inspect the chained local diagnostics and retain existing output.",
            cause_type=type(error).__name__, errno=getattr(error, "errno", None))
        parser.exit(1, str(diagnostic) + "\n")


if __name__ == "__main__":
    main()
