"""Build the pinned official static SQLCipher backend on a macOS build host."""
import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import time
import traceback
import urllib.error
import urllib.request

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.sqlcipher import digest
from scripts.ekdys_tools.validation import unique_fields
from scripts.ekdys_tools import native_source
from scripts.ekdys_tools.processes import run_process_group

VERSION = "4.20.0"
SOURCE_URL = "https://codeload.github.com/sqlcipher/sqlcipher/tar.gz/refs/tags/v4.20.0"
SOURCE_SHA256 = "38705f51b61ac0636a5fd064f9a77fafabc7227b2aa2513f1b14c8bb1102affc"
SOURCE_BYTES = 19645494
FLAGS = ["-O2", "-fPIC", "-DSQLITE_HAS_CODEC", "-DSQLCIPHER_CRYPTO_CC",
         "-DSQLITE_EXTRA_INIT=sqlcipher_extra_init",
         "-DSQLITE_EXTRA_SHUTDOWN=sqlcipher_extra_shutdown", "-DSQLITE_TEMP_STORE=3",
         "-DSQLITE_THREADSAFE=1", "-DSQLITE_OMIT_LOAD_EXTENSION", "-DSQLCIPHER_OMIT_LOG",
         "-DSQLITE_DEFAULT_FILE_PERMISSIONS=0600"]
ARTIFACTS = {"native_library": "lib/libsqlcipher.a", "native_header": "include/sqlcipher/sqlite3.h",
             "native_pkg_config": "lib/pkgconfig/sqlcipher.pc",
             "license": "share/licenses/sqlcipher/LICENSE.md"}


class NativeBuildError(ValueError):
    """Stable local diagnostic, with only selected non-secret context."""
    def __init__(self, code, stage, message, **details):
        self.code, self.stage = code, stage
        self.record = dict(code=code, stage=stage, message=message, **details)
        super().__init__(json.dumps(self.record, sort_keys=True))


def authenticated_source(path):
    try:
        return native_source.verified_source(path, SOURCE_SHA256)
    except ValueError as error:
        raise NativeBuildError("sqlcipher_source_invalid", "authenticate",
            "Official source must be a bounded regular archive matching the pinned SHA-256.",
            reason=str(error), expected_sha256=SOURCE_SHA256) from error


def target():
    machine = platform.machine()
    if sys.platform != "darwin" or machine not in ("arm64", "x86_64"):
        raise NativeBuildError("sqlcipher_target_unsupported", "target",
            "Automatic SQLCipher preparation requires a qualified macOS host (arm64 or x86_64).")
    return ("aarch64" if machine == "arm64" else "x86_64") + "-apple-darwin"


def source_identity():
    return dict(version=VERSION, url=SOURCE_URL, bytes=SOURCE_BYTES, sha256=SOURCE_SHA256)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        raise NativeBuildError("sqlcipher_download_redirect", "download",
            "SQLCipher source redirects are not allowed; use the fixed official URL.")


def download(destination):
    deadline = time.monotonic() + 60
    opener = urllib.request.build_opener(NoRedirect())
    request = urllib.request.Request(SOURCE_URL, headers={"Accept-Encoding": "identity"})
    with opener.open(request, timeout=30) as response, destination.open("xb") as output:
        content_length = response.headers.get("Content-Length")
        for valid, reason in ((response.status == 200, "status"),
                (response.geturl() == SOURCE_URL, "origin"),
                (response.headers.get("Content-Encoding", "identity") == "identity", "encoding"),
                (content_length is None or content_length == str(SOURCE_BYTES), "length")):
            if not valid:
                raise NativeBuildError("sqlcipher_download_response", "download",
                    "Official source response rejected before extraction.", reason=reason)
        total = 0
        while True:
            if time.monotonic() >= deadline:
                raise NativeBuildError("sqlcipher_download_timeout", "download",
                    "Source download exceeded its 60-second deadline.")
            block = response.read(65536)
            if time.monotonic() >= deadline:
                raise NativeBuildError("sqlcipher_download_timeout", "download",
                    "Source read completed after its 60-second download deadline.")
            if not block:
                break
            total += len(block)
            if total > SOURCE_BYTES:
                raise NativeBuildError("sqlcipher_download_size", "download",
                    "Source download exceeds the fixed archive size.", expected_bytes=SOURCE_BYTES,
                    observed_bytes=total)
            output.write(block)
        if total != SOURCE_BYTES:
            raise NativeBuildError("sqlcipher_download_incomplete", "download",
                "Source ended before the fixed archive size.", expected_bytes=SOURCE_BYTES,
                observed_bytes=total)


def run(command, cwd, environment, log):
    stage = Path(command[0]).name
    log.write(("+ " + " ".join(command) + "\n").encode())
    log.flush()
    try:
        _, code, outlived = run_process_group(command, lambda p: p.wait(timeout=180),
            cwd=cwd, env=environment, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
    except subprocess.TimeoutExpired as error:
        raise NativeBuildError("sqlcipher_command_timeout", stage,
            "Build command exceeded 180 seconds; inspect build.log; no success receipt is written.",
            timeout_seconds=180, log="build.log") from error
    except (OSError, RuntimeError) as error:
        raise NativeBuildError("sqlcipher_command_supervision", stage,
            "Command launch or process-group cleanup failed; inspect build.log and chained cause.",
            cause_type=type(error).__name__, errno=getattr(error, "errno", None), log="build.log") from error
    if outlived:
        raise NativeBuildError("sqlcipher_command_descendants", stage,
            "Descendants outlived the command; group cleanup completed, but the build is rejected.",
            exit_code=code, log="build.log")
    if code:
        raise NativeBuildError("sqlcipher_command_failed", stage,
            "Build command failed; inspect build.log; source and diagnostics are retained.",
            exit_code=code, log="build.log")


def load_receipt(path):
    """Consume a trusted local build record; it is never a release trust root."""
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 8192:
        raise NativeBuildError("sqlcipher_receipt_file", "receipt",
            "Receipt must be a regular non-symlink file of at most 8192 bytes.")
    try:
        record = json.loads(path.read_text(), object_pairs_hook=unique_fields)
    except (ValueError, UnicodeError) as error:
        raise NativeBuildError("sqlcipher_receipt_json", "receipt",
            "Receipt is not valid UTF-8 JSON with unique fields.") from error
    return verify_receipt(record, path.parent)


def verify_receipt(record, directory):
    if not isinstance(record, dict) or set(record) != {"format", "target", "source", "flags", "artifacts"}:
        raise NativeBuildError("sqlcipher_receipt_fields", "receipt", "Receipt fields differ from the fixed schema.")
    for field, valid in (("format", type(record["format"]) is int and record["format"] == 1),
            ("target", record["target"] == target()), ("source", record["source"] == source_identity()),
            ("flags", record["flags"] == FLAGS)):
        if not valid:
            raise NativeBuildError("sqlcipher_receipt_configuration", "receipt",
                "Receipt does not match the pinned configuration.", field=field)
    # Receipt-relative locations are fixed by this tool, never supplied in JSON.
    archive = directory / "source.tar.gz"
    authenticated_source(archive)
    prefix = directory / "install"
    actual = {}
    for name, relative in ARTIFACTS.items():
        try:
            actual[name] = digest(prefix / relative)
        except (OSError, ValueError, RuntimeError) as error:
            raise NativeBuildError("sqlcipher_artifact_invalid", "receipt",
                "Native artifact is missing, unreadable, linked, or over its size limit.",
                artifact=name, cause_type=type(error).__name__, errno=getattr(error, "errno", None)) from error
    if record["artifacts"] != actual:
        changed = [name for name in ARTIFACTS if not isinstance(record["artifacts"], dict)
            or record["artifacts"].get(name) != actual[name]]
        raise NativeBuildError("sqlcipher_receipt_artifacts", "receipt",
            "SQLCipher build artifacts differ from receipt; do not reuse or overwrite this prefix.",
            artifacts=changed or ["schema"])
    return prefix, {name: actual[name] for name in ("native_library", "native_header")}


def prepare(args):
    selected_target = target()
    output = args.output.absolute()
    if output.exists() or output.is_symlink():
        raise NativeBuildError("sqlcipher_output_exists", "prepare",
            "SQLCipher output directory must be new; existing build state is retained.")
    # Authenticate offline input before creating any build state.
    body = authenticated_source(args.source_archive) if args.source_archive else None
    tools = {name: shutil.which(name) for name in ("cc", "ar", "make", "tclsh")}
    if not all(tools.values()):
        raise NativeBuildError("sqlcipher_tools_missing", "prepare",
            "SQLCipher preparation requires cc, ar, make and tclsh on PATH.",
            missing=[name for name, value in tools.items() if value is None])
    output.mkdir(mode=0o700)
    archive = output / "source.tar.gz"
    if body is None:
        try:
            download(archive)
        except urllib.error.HTTPError as error:
            raise NativeBuildError("sqlcipher_download_http", "download",
                "Official HTTPS source returned an HTTP error; no redirect or retry is attempted.",
                http_status=error.code) from error
        except (urllib.error.URLError, TimeoutError) as error:
            reason = getattr(error, "reason", error)
            raise NativeBuildError("sqlcipher_download_transport", "download",
                "Official HTTPS request failed; check TLS trust, connectivity and the download deadline.",
                cause_type=type(reason).__name__, errno=getattr(reason, "errno", None)) from error
        body = authenticated_source(archive)
    else:
        archive.write_bytes(body)
    try:
        source = native_source.extract_source(body, output, "sqlcipher-" + VERSION)
    except (ValueError, tarfile.TarError, OSError) as error:
        raise NativeBuildError("sqlcipher_archive_invalid", "extract",
            "Authenticated source cannot be safely expanded within the fixed archive budgets.",
            cause_type=type(error).__name__, errno=getattr(error, "errno", None)) from error
    build, prefix = output / "build", output / "install"
    build.mkdir()
    for relative in ARTIFACTS.values():
        (prefix / relative).parent.mkdir(parents=True, exist_ok=True)
    # Build tools inherit normal host discovery; compiler/linker injection is
    # not accepted as a way to change the pinned native backend.
    environment = {k: v for k, v in os.environ.items() if k not in
        {"CC", "CXX", "CFLAGS", "CPPFLAGS", "LDFLAGS", "LIBS", "AR", "MAKEFLAGS",
         "CPATH", "C_INCLUDE_PATH", "LIBRARY_PATH", "DYLD_LIBRARY_PATH"}}
    with (output / "build.log").open("xb") as log:
        run([str(source / "configure"), "--prefix=" + str(prefix), "--with-tempstore=always",
             "--disable-tcl", "--disable-shared", "--enable-static", "CC=" + tools["cc"],
             "CFLAGS=" + " ".join(FLAGS), "LDFLAGS=-framework Security -framework CoreFoundation"],
             build, environment, log)
        run([tools["make"], "-j1", "sqlite3.c", "sqlite3.h"], build, environment, log)
        run([tools["cc"], *FLAGS, "-c", "sqlite3.c", "-o", "sqlcipher.o"], build, environment, log)
        run([tools["ar"], "rcs", str(prefix / ARTIFACTS["native_library"]), "sqlcipher.o"],
            build, environment, log)
    shutil.copyfile(build / "sqlite3.h", prefix / ARTIFACTS["native_header"])
    shutil.copyfile(source / "LICENSE.md", prefix / ARTIFACTS["license"])
    pc = prefix / "lib/pkgconfig/sqlcipher.pc"
    pc.write_text("prefix=${pcfiledir}/../..\nlibdir=${prefix}/lib\nincludedir=${prefix}/include/sqlcipher\n"
        "Name: SQLCipher\nDescription: Official SQLCipher " + VERSION + " with system CommonCrypto\n"
        "Version: 3.54.1\nLibs: -L${libdir} -lsqlcipher\n"
        "Libs.private: -framework Security -framework CoreFoundation\nCflags: -I${includedir}\n")
    record = dict(format=1, target=selected_target, source=source_identity(), flags=FLAGS,
                  artifacts={name: digest(prefix / relative) for name, relative in ARTIFACTS.items()})
    # Verify the original authenticated archive has not changed during build.
    verify_receipt(record, output)
    with (output / "receipt.json").open("x") as receipt:
        json.dump(record, receipt, indent=2)
        receipt.write("\n")
    try:
        print(json.dumps(dict(prepared=True, target=selected_target,
            receipt_sha256=file_sha256(output / "receipt.json"))), flush=True)
    except OSError as error:
        raise NativeBuildError("sqlcipher_result_delivery_failed", "report",
            "Build receipt was written, but result delivery failed; inspect and verify the receipt before continuing.",
            errno=error.errno, receipt_written=True) from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new native build directory")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--source-archive", type=Path, help="offline official archive with pinned SHA-256")
    source.add_argument("--download", action="store_true", help="explicitly fetch the fixed official HTTPS source")
    args = parser.parse_args()
    try:
        prepare(args)
    except NativeBuildError as error:
        if error.__cause__ is not None:
            traceback.print_exc()
        parser.exit(1, str(error) + "\n")
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        diagnostic = NativeBuildError("sqlcipher_preparation_failed", "prepare",
            "Preparation failed; inspect retained source and build.log when present. No success is implied.",
            cause_type=type(error).__name__, errno=getattr(error, "errno", None))
        # Full chained traceback is local build diagnostics, never the private setup log.
        traceback.print_exc()
        parser.exit(1, str(diagnostic) + "\n")


if __name__ == "__main__":
    main()
