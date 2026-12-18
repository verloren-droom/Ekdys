"""Record declared test conditions without starting a service or reading secrets."""
import argparse
import json
import os
from pathlib import Path


CHOICES = {
    "authority": ("none", "separate-system", "state-service", "hardware"),
    "mail": ("not-configured", "configured"),
    "target": ("none", "linux-arm64", "linux-x64", "macos-arm64", "windows", "android", "ios"),
    "second_endpoint": ("no", "yes"),
}


class ReportArguments(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "availability_arguments_invalid\n")


def main():
    parser = ReportArguments(description=__doc__, allow_abbrev=False)
    parser.add_argument("--log", type=Path, required=True)
    for field, choices in CHOICES.items():
        parser.add_argument("--" + field.replace("_", "-"), choices=choices, required=True)
    args = parser.parse_args()
    report = dict(version=1, operation="inputs.report", status="declared",
                  availability={name: getattr(args, name) for name in CHOICES})
    try:
        with open(args.log, "x", encoding="ascii", opener=lambda path, flags: os.open(path, flags, 0o600)) as output:
            json.dump(report, output, separators=(",", ":"))
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
    except OSError:
        parser.exit(1, "availability_report_failed\n")


if __name__ == "__main__":
    main()
