"""Qualify a separately trusted media package using synthetic fixtures only.

This executable test is not a hostile-file sandbox or a product decoding API.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from scripts import ROOT
from scripts.build import media

FIXTURES = ROOT / "tests/fixtures/media"


def run(binary, args, source=None):
    return subprocess.run([str(binary), "-hide_banner", "-nostdin", *args], stdin=source,
                          capture_output=True, timeout=10, env={"LC_ALL": "C"})


def inventory(binary, option, pattern):
    result = run(binary, [option])
    if result.returncode:
        raise ValueError("inventory_failed:" + option)
    return {match.group(1).split(",")[0]
            for line in result.stdout.decode().splitlines()
            if (match := re.match(pattern, line)) and match.group(1) != "="}


def qualify(binary):
    p = media.read_profile()
    for field, option, pattern in [
        ("decoders", "-decoders", r"^ [VAS][A-Z.]{5}\s+(\S+)"),
        ("encoders", "-encoders", r"^ [VAS][A-Z.]{5}\s+(\S+)"),
        ("demuxers", "-demuxers", r"^ [D ][E ]\s+(\S+)"),
        ("muxers", "-muxers", r"^ [D ][E ]\s+(\S+)"),
    ]:
        actual = inventory(binary, option, pattern)
        expected = {v.removeprefix("image_") if field == "demuxers" else v for v in p[field]}
        if field == "muxers":
            expected = {v.removeprefix("pcm_") for v in expected}
        if field == "decoders":
            expected |= set(p["decoder_dependencies"])
        if actual != expected:
            raise ValueError(f"inventory_mismatch:{field}:{sorted(actual ^ expected)}")
    result = run(binary, ["-protocols"])
    protocols = {v.strip() for v in result.stdout.decode().splitlines() if v.startswith("  ")}
    if result.returncode or protocols != set(p["protocols"]):
        raise ValueError("protocol_inventory_mismatch")
    license_result = run(binary, ["-L"])
    if license_result.returncode or b"Lesser General Public License" not in license_result.stdout:
        raise ValueError("license_mismatch")
    records = []
    cases = json.loads((FIXTURES / "cases.json").read_text())["cases"]
    common = ["-v", "error", "-xerror", "-threads", "1", "-err_detect", "explode",
              "-protocol_whitelist", "fd,pipe", "-i", "fd:", "-threads", "1", "-filter_threads", "1"]
    for case in cases:
        path = FIXTURES / case["file"]
        if hashlib.sha256(path.read_bytes()).hexdigest() != case["input_sha256"]:
            raise ValueError("fixture_digest_mismatch")
        output = (["-map", "0:v:0", "-frames:v", "2", "-pix_fmt", "rgba", "-f", "rawvideo"]
                  if case["kind"] == "video" else
                  ["-map", "0:a:0", "-ac", "1", "-ar", "48000", "-c:a", "pcm_s16le", "-f", "s16le"])
        start = time.monotonic()
        with path.open("rb") as source:
            decoded = run(binary, [*common, *output, "pipe:1"], source)
        passed = (decoded.returncode == 0 and len(decoded.stdout) == case["output_bytes"]
                  and hashlib.sha256(decoded.stdout).hexdigest() == case["output_sha256"])
        records.append(dict(name=case["name"], passed=passed, code=decoded.returncode,
                            bytes=len(decoded.stdout), seconds=time.monotonic() - start))
        if not passed:
            raise ValueError("decode_mismatch:" + json.dumps(records[-1]) + ":" + decoded.stderr.decode()[:1000])
    # The decoder has no built-in network or path protocol. Never bind a listener.
    for forbidden in ("file:/synthetic-does-not-exist", "http://127.0.0.1:1/synthetic",
                      "https://127.0.0.1:1/synthetic", "tcp://127.0.0.1:1", "concat:pipe:0"):
        result = run(binary, ["-v", "error", "-i", forbidden, "-f", "rawvideo", "pipe:1"])
        if result.returncode == 0 or result.stdout or b"Protocol not found" not in result.stderr:
            raise ValueError("forbidden_protocol_accepted")
    with tempfile.TemporaryFile() as malformed:
        malformed.write(b"synthetic malformed input\x00" * 8)
        malformed.seek(0)
        result = run(binary, [*common, "-f", "rawvideo", "pipe:1"], malformed)
        if result.returncode == 0 or result.stdout:
            raise ValueError("malformed_input_accepted")
    # Fresh valid operation after refusals: process exits cannot poison recovery.
    with (FIXTURES / "png.bin").open("rb") as source:
        recovery = run(binary, [*common, "-frames:v", "1", "-pix_fmt", "rgba",
                                "-f", "rawvideo", "pipe:1"], source)
    png = next(c for c in cases if c["name"] == "png")
    if recovery.returncode or hashlib.sha256(recovery.stdout).hexdigest() != png["output_sha256"]:
        raise ValueError("decode_recovery_failed")
    return dict(cases=records, forbidden_protocols=5, malformed_refused=True,
                recovery=True, fixture_bytes=sum(c["input_bytes"] for c in cases),
                runtime_isolation_qualified=False,
                scope="Synthetic decoder build qualification, not Host authority, hostile-input sandbox, playback or device capacity.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--expected-sha256", required=True)
    parser.add_argument("--target", choices=("macos-arm64", "linux-arm64-musl"), required=True)
    parser.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()
    if args.report.exists():
        parser.error("report already exists")
    manifest, files = media.inspect_package(args.archive, args.expected_sha256, args.target)
    with tempfile.TemporaryDirectory(prefix="ekdys-media-check-") as directory:
        binary = Path(directory) / "backend"
        binary.write_bytes(files["bin/ekdys-media-backend"])
        binary.chmod(0o700)
        report = qualify(binary)
    report["package_sha256"] = args.expected_sha256
    report["binary_sha256"] = manifest["binary_sha256"]
    with args.report.open("x") as output:
        json.dump(report, output, indent=2)
        output.write("\n")
    print(json.dumps(dict(passed=True, decode_cases=len(report["cases"]),
                          report=str(args.report), runtime_isolation_qualified=False)))


if __name__ == "__main__":
    main()
