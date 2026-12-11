"""Bundle the existing private setup wizard as an executable Python zip app."""
import argparse
from pathlib import Path
import zipfile

from scripts import ROOT


NAME = "ekdys-setup"
SOURCES = (
    "scripts/__init__.py",
    "scripts/ekdys_tools/__init__.py",
    "scripts/ekdys_tools/private_setup_guide.py",
    "scripts/setup/__init__.py",
    "scripts/setup/private.py",
)
ENTRY = b"from scripts.setup.private import main\n\nraise SystemExit(main())\n"


def build(output):
    sources = [(name, (ROOT / name).read_bytes()) for name in SOURCES]
    with output.open("xb") as stream:
        stream.write(b"#!/usr/bin/env python3\n")
        with zipfile.ZipFile(stream, "w") as archive:
            for name, data in [("__main__.py", ENTRY), *sources]:
                archive.writestr(zipfile.ZipInfo(name), data, compress_type=zipfile.ZIP_DEFLATED)
    output.chmod(0o755)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new path for the setup executable")
    build(parser.parse_args().output)


if __name__ == "__main__":
    main()
