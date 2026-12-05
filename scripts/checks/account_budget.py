"""Verify durable account and mail windows as separately bounded supplements."""
import argparse
import json
import os
from pathlib import Path
import sys

from scripts import ROOT
from scripts.ekdys_tools.check_process import CheckProcess
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.rust_toolchain import rust_environment
from scripts.ekdys_tools.sqlcipher import storage_environment

TESTS = (
    "accounts::users::tests::budget::real_window_expiry_retains_eight_reservations_across_reopen_then_allows_new_login",
    "accounts::mail::configuration::tests::real_send_window_reopens_without_refunding_mailbox_cooldown",
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlcipher-prefix", type=Path,
                        help="explicit prepared native prefix; run after the original storage plan")
    arguments = parser.parse_args()
    if arguments.sqlcipher_prefix:
        environment, _ = storage_environment(arguments.sqlcipher_prefix)
        common = ["--features", "sqlcipher", "--target-dir", str(ROOT / "target/product-storage")]
    else:
        environment = rust_environment(os.environ.copy())
        common = []
    environment.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
    environment.update(CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="1")
    sources = [ROOT / "Cargo.lock", ROOT / "rust-toolchain.toml", Path(__file__),
               ROOT / "scripts/ekdys_tools/check_process.py",
               ROOT / "scripts/ekdys_tools/processes.py",
               ROOT / "scripts/ekdys_tools/validation.py",
               *(ROOT / "apps/ekdys-server/src/accounts").rglob("*.rs"),
               ROOT / "apps/ekdys-server/src/accounts.rs",
               ROOT / "apps/ekdys-server/src/private_file.rs"]
    before = {str(p.relative_to(ROOT)): file_sha256(p)
              for p in sources}
    for test in TESTS:
        command = [environment["CARGO"], "test", "-p", "ekdys-server", "--lib", *common,
                   "--locked", "--offline", test, "--", "--ignored", "--exact", "--test-threads=1"]
        with CheckProcess(command, environment, timeout=180, budget=131072, stages=False) as child:
            try:
                code = child.finish()
            finally:
                for name, output in child.output.items():
                    stream = sys.stdout.buffer if name == "stdout" else sys.stderr.buffer
                    stream.write(output)
                    stream.flush()
            output = bytes(child.output["stdout"]).decode("utf-8", errors="strict")
            if code or f"test {test} ... ok" not in output or "1 passed; 0 failed" not in output:
                raise RuntimeError("durable account/mail window test missing or failed")
    if any(file_sha256(ROOT / p) != digest
           for p, digest in before.items()):
        raise RuntimeError("account sources changed during the window check")
    print(json.dumps({"passed": True, "tests": TESTS, "sources_sha256": before,
                      "sqlcipher": bool(arguments.sqlcipher_prefix),
                      "scope": "synthetic ordinary account and mail transport; eight durable reservations, explicit reopen, "
                               "actual 60s expiry and new legal operations, retained 300s mailbox cooldown; no global rollback qualification"}))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, UnicodeError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
