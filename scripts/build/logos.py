"""Generate project icons and the native launch artwork from the brand sources."""

import argparse
import io
import json
from pathlib import Path
import struct
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
CLIENT = ROOT / "apps/ekdys-client"
BRAND = CLIENT / "assets/brand"
APP = BRAND / "logo.svg"
CLI = ROOT / "apps/ekdys-cli/assets/logo.svg"
SERVER = ROOT / "apps/ekdys-server/assets/logo.svg"
PAPER = "#F8FAF7"
SPLASH_PALETTES = {
    "light": ("#ECECF6", "#F9F8FF"),
    "dark": ("#1C2136", "#E3E4F6"),
}
XCODE_INFO = {"version": 1, "author": "xcode"}


def svg_image(source, size, background=None):
    from PIL import Image
    from resvg_py import svg_to_bytes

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


def splash_files():
    root = ET.parse(APP).getroot()
    fill = root.find("{*}g").attrib["fill"]
    paths = {path.attrib["id"]: " ".join(path.attrib["d"].split())
             for path in root.findall(".//{*}path")}

    def json_text(value):
        return json.dumps(value, indent=2) + "\n"

    def path(name):
        return f'<path fill="{fill}" d="{paths[name]}"/>'

    def appearance(mode):
        return {"appearances": [{"appearance": "luminosity", "value": "dark"}]} if mode == "dark" else {}

    catalog = CLIENT / "ios/Runner/Assets.xcassets"
    backgrounds = []
    for mode, (background, _) in SPLASH_PALETTES.items():
        rgb = {channel: "0x" + background[index:index + 2]
               for channel, index in (("red", 1), ("green", 3), ("blue", 5))}
        backgrounds.append({
            "color": {"color-space": "srgb", "components": {"alpha": "1.000", **rgb}},
            "idiom": "universal",
            **appearance(mode),
        })
    yield catalog / "SplashBackground.colorset/Contents.json", json_text({
        "colors": backgrounds,
        "info": XCODE_INFO,
    })
    for asset, view_box, images in (
        ("Logo", 160, {f"badge-{mode}.svg": f'<circle cx="80" cy="80" r="80" fill="{badge}"/>'
                       for mode, (_, badge) in SPLASH_PALETTES.items()}),
        ("SplashBackStone", 128, {"mark.svg": path("back-stone")}),
        ("SplashFrontStone", 128, {"mark.svg": path("front-stone")}),
        ("SplashClaw", 128, {"mark.svg": path("claw")}),
        ("SplashBody", 128, {"mark.svg": "\n".join(
            path(name) for name in ("rear-leg", "middle-leg", "front-leg", "body")
        )}),
    ):
        directory = catalog / f"{asset}.imageset"
        entries = []
        for filename, artwork in images.items():
            yield directory / filename, (
                f'<svg xmlns="http://www.w3.org/2000/svg" width="{view_box}" height="{view_box}" '
                f'viewBox="0 0 {view_box} {view_box}">\n{artwork}\n</svg>\n'
            )
            entries.append({"filename": filename, "idiom": "universal",
                            **appearance("dark" if filename == "badge-dark.svg" else "light")})
        yield directory / "Contents.json", json_text({
            "images": entries,
            "info": XCODE_INFO,
            "properties": {"preserves-vector-representation": True},
        })

    res = CLIENT / "android/app/src/main/res"
    for mode, (background, badge) in SPLASH_PALETTES.items():
        directory = "values-night" if mode == "dark" else "values"
        yield res / directory / "splash_colors.xml", (
            '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n'
            f'    <color name="splash_background">{background}</color>\n'
            f'    <color name="splash_medallion">{badge}</color>\n'
            '</resources>\n'
        )
    android_paths = {name.replace("-", "_"): data for name, data in paths.items()}
    values = [f'    <color name="logo_mark">{fill}</color>']
    values.extend(
        f'    <string name="logo_{name}" translatable="false">{data}</string>'
        for name, data in android_paths.items()
    )
    yield res / "values/logo_artwork.xml", (
        '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n'
        + "\n".join(values) + "\n</resources>\n"
    )
    drawable = [
        f'    <path android:fillColor="@color/logo_mark" android:pathData="@string/logo_{name}"/>'
        for name in android_paths
    ]
    yield res / "drawable/logo.xml", (
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="48dp" android:height="48dp" android:viewportWidth="128" android:viewportHeight="128">\n'
        + "\n".join(drawable) + "\n</vector>\n"
    )


def export_splash():
    for path, content in splash_files():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")


def android_icons():
    res = CLIENT / "android/app/src/main/res"
    for density, size in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)):
        png(APP, res / f"mipmap-{density}/ic_launcher.png", size)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    splash = parser.add_mutually_exclusive_group()
    splash.add_argument("--splash-only", action="store_true", help="generate only the native launch artwork")
    splash.add_argument("--check-splash", action="store_true", help="check the native launch artwork without writing it")
    args = parser.parse_args()
    if args.check_splash:
        mismatches = [str(path.relative_to(ROOT)) for path, content in splash_files()
                      if not path.is_file() or path.read_text(encoding="utf-8") != content]
        if mismatches:
            parser.exit(1, "Regenerate native launch artwork with --splash-only:\n" + "\n".join(mismatches) + "\n")
        return
    if args.splash_only:
        export_splash()
        return

    apple_icons("macos")
    apple_icons("ios")
    export_splash()
    android_icons()
    ico(APP, CLIENT / "windows/runner/resources/app_icon.ico")
    ico(SERVER, SERVER.with_suffix(".ico"))
    png(APP, BRAND / "logo.png", 256)
    png(APP, CLIENT / "macos/Runner/Assets.xcassets/TrayIcon.imageset/logo.png", 64)
    png(CLI, BRAND / "cli/logo.png", 128)
    png(SERVER, BRAND / "server/logo.png", 128)


if __name__ == "__main__":
    main()
