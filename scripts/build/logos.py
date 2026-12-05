"""Export the checked-in platform icons. Install resvg-py and Pillow to regenerate."""

import io
import json
from pathlib import Path
import struct
import xml.etree.ElementTree as ET

from PIL import Image
from resvg_py import svg_to_bytes


ROOT = Path(__file__).resolve().parents[2]
CLIENT = ROOT / "apps/ekdys-client"
BRAND = CLIENT / "assets/brand"
APP = BRAND / "logo.svg"
CLI = ROOT / "apps/ekdys-cli/assets/logo.svg"
SERVER = ROOT / "apps/ekdys-server/assets/logo.svg"
PAPER = "#F8FAF7"


def svg_image(source, size, background=None):
    data = svg_to_bytes(svg_path=str(source), width=size, height=size,
                        background=background, skip_system_fonts=True)
    return Image.open(io.BytesIO(data)).convert("RGB" if background else "RGBA")


def png(source, path, size, background=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    svg_image(source, size, background).save(path, optimize=True)


def ico(source, path):
    images = []
    for side in (16, 24, 32, 48, 64, 128, 256):
        out = io.BytesIO()
        svg_image(source, side).save(out, format="PNG")
        images.append((side, out.getvalue()))
    offset = 6 + 16 * len(images)
    with path.open("wb") as file:
        file.write(struct.pack("<HHH", 0, 1, len(images)))
        for side, data in images:
            file.write(struct.pack("<BBBBHHII", side % 256, side % 256, 0, 0, 1, 32, len(data), offset))
            offset += len(data)
        for _, data in images:
            file.write(data)


def apple_icons(platform):
    catalog = CLIENT / platform / "Runner/Assets.xcassets/AppIcon.appiconset"
    images = json.loads((catalog / "Contents.json").read_text())["images"]
    for entry in {i["filename"]: i for i in images}.values():
        size = int(float(entry["size"].split("x")[0]) * int(entry["scale"][:-1]))
        png(APP, catalog / entry["filename"], size, PAPER if platform == "ios" else None)


def android_icons():
    res = CLIENT / "android/app/src/main/res"
    for density, size in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)):
        png(APP, res / f"mipmap-{density}/ic_launcher.png", size)
    root = ET.parse(APP).getroot()
    fill = root.find("{*}g").attrib["fill"]
    paths = ["    <path android:fillColor=\"{}\" android:pathData=\"{}\"/>".format(
        fill, " ".join(path.attrib["d"].split())) for path in root.findall(".//{*}path")]
    (res / "drawable").mkdir(exist_ok=True)
    (res / "drawable/logo.xml").write_text(
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="48dp" android:height="48dp" android:viewportWidth="128" android:viewportHeight="128">\n'
        + "\n".join(paths) + "\n</vector>\n", encoding="utf-8")


def main():
    apple_icons("macos")
    apple_icons("ios")
    png(APP, CLIENT / "ios/Runner/Assets.xcassets/Logo.imageset/logo.png", 216)
    android_icons()
    ico(APP, CLIENT / "windows/runner/resources/app_icon.ico")
    ico(SERVER, SERVER.with_suffix(".ico"))
    png(APP, BRAND / "logo.png", 256)
    png(APP, CLIENT / "macos/Runner/Assets.xcassets/TrayIcon.imageset/logo.png", 64)
    png(CLI, BRAND / "cli/logo.png", 128)
    png(SERVER, BRAND / "server/logo.png", 128)


if __name__ == "__main__":
    main()
