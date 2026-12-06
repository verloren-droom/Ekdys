"""Offline, pinned builds and deterministic packaging of the optional decoder.

This is a maintainer build tool, not a downloader, installer or runtime admission
authority. It never searches PATH for a decoder or executes an incoming package.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tarfile
# The distribution archive also carries this recipe and its support modules.
if __package__:
    from scripts.ekdys_tools import native_source
    from scripts.ekdys_tools.processes import run_process_group
else:
    from ekdys_tools import native_source
    from ekdys_tools.processes import run_process_group

DIRECTORY = Path(__file__).resolve().parent
PROFILE = DIRECTORY / "media_profile.json"
SUPPORT = Path(native_source.__file__).resolve().parent
MAX_PACKAGE = 8 * 1024 * 1024
MAX_INSTALLED = 16 * 1024 * 1024


def digest(body):
    return hashlib.sha256(body).hexdigest()


def read_profile():
    return json.loads(PROFILE.read_text())


def configure(profile):
    flags = [
        "--disable-everything", "--disable-autodetect", "--disable-network",
        "--disable-doc", "--disable-debug", "--disable-ffplay", "--disable-ffprobe",
        "--disable-avdevice", "--disable-shared", "--enable-static", "--enable-small",
        "--disable-videotoolbox", "--disable-audiotoolbox", "--disable-securetransport",
        "--enable-ffmpeg", "--enable-avcodec", "--enable-avformat", "--enable-avfilter",
        "--enable-swscale", "--enable-swresample", "--enable-zlib",
    ]
    for field, option in [("protocols", "protocol"), ("demuxers", "demuxer"),
                          ("decoders", "decoder"), ("parsers", "parser"),
                          ("encoders", "encoder"), ("muxers", "muxer"), ("filters", "filter")]:
        flags.append(f"--enable-{option}=" + ",".join(profile[field]))
    return flags


def canonical(value):
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode()


def package(files, target):
    """Metadata fixed for byte-identical archives given identical inputs."""
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        for name, (body, executable) in sorted(files.items()):
            if not re.fullmatch(r"[A-Za-z0-9_./-]+", name) or any(
                    p in ("", ".", "..") for p in name.split("/")):
                raise ValueError("package_path_invalid")
            item = tarfile.TarInfo(name)
            item.mode = 0o755 if executable else 0o644
            item.size = len(body)
            archive.addfile(item, io.BytesIO(body))
    with target.open("xb") as output:
        with gzip.GzipFile(fileobj=output, mode="wb", filename="", mtime=0, compresslevel=9) as compressed:
            compressed.write(buffer.getvalue())


def inspect_package(path, expected, target):
    """Offline integrity check. Expected digest must come from trusted metadata.

    No member is executed or installed. Self-reported digests are insufficient.
    """
    with path.open("rb") as stream:
        body = stream.read(MAX_PACKAGE + 1)
    if len(body) > MAX_PACKAGE or digest(body) != expected:
        raise ValueError("package_digest_mismatch")
    # Bound expansion before tarfile can interpret PAX/long-name headers.
    with gzip.GzipFile(fileobj=io.BytesIO(body), mode="rb") as compressed:
        expanded = compressed.read(MAX_INSTALLED + 65_536 + 1)
    if len(expanded) > MAX_INSTALLED + 65_536:
        raise ValueError("package_expansion_too_large")
    files = {}
    total = 0
    with tarfile.open(fileobj=io.BytesIO(expanded), mode="r:") as archive:
        for item in archive:
            total += item.size
            if (not item.isfile() or item.name in files or item.size < 0
                    or total > MAX_INSTALLED or len(files) >= 16):
                raise ValueError("package_archive_invalid")
            files[item.name] = archive.extractfile(item).read()
    if "component.json" not in files:
        raise ValueError("package_manifest_missing")
    manifest = json.loads(files.pop("component.json"))
    profile = read_profile()
    if (manifest.get("component"), manifest.get("version"), manifest.get("profile"),
        manifest.get("target"), manifest.get("runtime_admitted")) != (
            profile["component"], profile["version"], profile["profile"], target, False):
        raise ValueError("package_target_or_identity_mismatch")
    required = {"bin/ekdys-media-backend", "LICENSES/FFmpeg-LGPL-2.1.txt",
                "LICENSES/FFmpeg-LICENSE.md", "LICENSES/zlib-README", "NOTICE.txt",
                "build/media.py", "build/media_profile.json", "build/ekdys_tools/__init__.py",
                "build/ekdys_tools/processes.py", "build/ekdys_tools/native_source.py"}
    if target == "linux-arm64-musl":
        required |= {"LICENSES/musl-COPYRIGHT", "LICENSES/GCC-COPYING.RUNTIME", "LICENSES/GCC-COPYING3"}
    if set(files) != required or set(manifest.get("files", {})) != required:
        raise ValueError("package_members_invalid")
    for name, content in files.items():
        if manifest["files"][name] != dict(bytes=len(content), sha256=digest(content)):
            raise ValueError("package_member_digest_mismatch")
    if (manifest.get("sources") != profile
            or manifest.get("binary_sha256") != digest(files["bin/ekdys-media-backend"])):
        raise ValueError("package_profile_mismatch")
    return manifest, files


def build(args):
    profile = read_profile()
    # All source checks precede resource creation or execution of configure.
    archives = {name: native_source.verified_source(getattr(args, name + "_source"), profile[name]["sha256"])
                for name in ("ffmpeg", "zlib")}
    # Multicall tools (llvm-ranlib -> llvm-ar, ld.lld -> rust-lld) use argv[0].
    # Preserve the explicitly selected basename while checking the final file.
    cc, ar, ranlib = [p.absolute() for p in (args.cc, args.ar, args.ranlib)]
    linker = args.linker.absolute() if args.linker else None
    if args.target == "linux-arm64-musl" and linker is None:
        raise ValueError("linux_linker_required")
    if args.target == "linux-arm64-musl" and args.strip is None:
        raise ValueError("linux_strip_required")
    if not all(p.is_file() and os.access(p, os.X_OK) for p in (cc, ar, ranlib, linker) if p):
        raise ValueError("toolchain_unavailable")
    if args.work_dir.exists():
        raise ValueError("work_directory_exists")
    if args.target == "macos-arm64" and (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        raise ValueError("build_host_unsupported")
    work = args.work_dir.absolute()
    work.mkdir(parents=True)
    sources = {name: native_source.extract_source(body, work, name + "-" + profile[name]["version"])
               for name, body in archives.items()}
    environment = {key: value for key, value in os.environ.items()
                   if key in ("PATH", "TMPDIR", "SYSTEMROOT", "SDKROOT", "DEVELOPER_DIR")}
    environment.update(CC=str(cc), AR=str(ar), RANLIB=str(ranlib),
                       CFLAGS="-Os -fPIC -ffunction-sections -fdata-sections",
                       LC_ALL="C", TZ="UTC", SOURCE_DATE_EPOCH="0", ZERO_AR_DATE="1")
    if linker:
        environment["LDFLAGS"] = ("-fuse-ld=" + str(linker)
                                  + " -static-pie -Wl,-z,relro,-z,now,-z,noexecstack")
    if args.target == "linux-arm64-musl":
        environment["CHOST"] = "aarch64-linux-musl"
    commands = []

    def run(command, cwd):
        commands.append([str(v) for v in command])
        with (work / "build.log").open("ab") as log:
            _, code, outlived = run_process_group(
                command, lambda child: child.wait(timeout=360), cwd=cwd,
                env=environment, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
            if code or outlived:
                raise RuntimeError(f"build_command_failed: exit={code}, descendants={outlived}")

    prefix = work / "zlib-install"
    run([str(sources["zlib"] / "configure"), "--static", "--prefix=" + str(prefix)], sources["zlib"])
    run(["make", "-j2", "install"], sources["zlib"])
    output = work / "ffmpeg-build"
    output.mkdir()
    flags = configure(profile) + ["--cc=" + str(cc), "--ar=" + str(ar), "--ranlib=" + str(ranlib),
                                  "--extra-cflags=" + environment["CFLAGS"] + " -I" + str(prefix / "include")]
    if args.strip:
        flags.append("--strip=" + str(args.strip.absolute()))
    if args.target == "linux-arm64-musl":
        flags += ["--enable-cross-compile", "--target-os=linux", "--arch=aarch64", "--enable-pic",
                  "--extra-ldflags=" + environment["LDFLAGS"] + " -Wl,--gc-sections -L" + str(prefix / "lib")]
    else:
        flags += ["--extra-ldflags=-Wl,-dead_strip -L" + str(prefix / "lib")]
    run([str(sources["ffmpeg"] / "configure"), *flags], output)
    run(["make", "-j2", "ffmpeg"], output)
    files, manifest = component_files(profile, args.target, (output / "ffmpeg").read_bytes(), sources,
                                     args.runtime_licenses)
    archive = work / ("ekdys-media-" + args.target + ".tar.gz")
    package(files, archive)
    receipt = dict(manifest=manifest, commands=commands,
                   toolchain={str(p): digest(p.read_bytes()) for p in (cc, ar, ranlib, linker) if p},
                   package_bytes=archive.stat().st_size,
                   installed_bytes=sum(len(body) for body, _ in files.values()),
                   package_sha256=digest(archive.read_bytes()), package=str(archive),
                   source_signature_verified_by_this_tool=False,
                   note="Pinned checksums; publisher signature and runtime/release qualification are separate.")
    (work / "build.json").write_bytes(canonical(receipt))
    print(json.dumps({key: receipt[key] for key in
                      ("package", "package_bytes", "installed_bytes", "package_sha256")}, indent=2))


def component_files(profile, target, binary, sources, runtime_licenses=None):
    """Assemble files without granting runtime admission or publishing."""
    notices = (
        "Ekdys optional basic media backend. No runtime admission is implied.\n"
        "FFmpeg " + profile["ffmpeg"]["version"] + ": LGPL-2.1-or-later.\n"
        "zlib " + profile["zlib"]["version"] + ": Zlib license.\n"
        "Unmodified source archives and the exact build recipe must accompany a release\n"
        "or be made available as required by the licenses. No GPL/nonfree options enabled.\n"
        "Sources: " + profile["ffmpeg"]["url"] + "\n" + profile["zlib"]["url"] + "\n"
    ).encode()
    files = {
        "bin/ekdys-media-backend": (binary, True),
        "LICENSES/FFmpeg-LGPL-2.1.txt": ((sources["ffmpeg"] / "COPYING.LGPLv2.1").read_bytes(), False),
        "LICENSES/FFmpeg-LICENSE.md": ((sources["ffmpeg"] / "LICENSE.md").read_bytes(), False),
        "LICENSES/zlib-README": ((sources["zlib"] / "README").read_bytes(), False),
        "NOTICE.txt": (notices, False),
        "build/media.py": (Path(__file__).read_bytes(), False),
        "build/media_profile.json": (PROFILE.read_bytes(), False),
    }
    for name in ("__init__.py", "processes.py", "native_source.py"):
        files[f"build/ekdys_tools/{name}"] = ((SUPPORT / name).read_bytes(), False)
    if target == "linux-arm64-musl":
        license_dir = runtime_licenses or DIRECTORY / "media_licenses"
        for name in ("musl-COPYRIGHT", "GCC-COPYING.RUNTIME", "GCC-COPYING3"):
            files["LICENSES/" + name] = ((license_dir / name).read_bytes(), False)
    manifest = dict(component=profile["component"], version=profile["version"],
                    target=target, profile=profile["profile"], sources=profile,
                    binary_sha256=digest(binary),
                    files={name: dict(bytes=len(body), sha256=digest(body))
                           for name, (body, _) in files.items()},
                    runtime_admitted=False)
    files["component.json"] = (canonical(manifest), False)
    return files, manifest


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    builder = commands.add_parser("build", help="Build offline from pinned upstream sources")
    checker = commands.add_parser("verify", help="Inspect an archive against an independent trusted digest")
    for command in (builder, checker):
        command.add_argument("--target", required=True, choices=("macos-arm64", "linux-arm64-musl"))
    builder.add_argument("--ffmpeg-source", type=Path, required=True)
    builder.add_argument("--zlib-source", type=Path, required=True)
    builder.add_argument("--cc", type=Path, required=True)
    builder.add_argument("--ar", type=Path, required=True)
    builder.add_argument("--ranlib", type=Path, required=True)
    builder.add_argument("--linker", type=Path, help="Explicit ld.lld path for Linux cross builds")
    builder.add_argument("--strip", type=Path, help="Explicit target-capable strip, required for Linux")
    builder.add_argument("--runtime-licenses", type=Path,
                         help="musl/GCC license directory; use ../LICENSES for a bundled recipe")
    builder.add_argument("--work-dir", type=Path, required=True)
    checker.add_argument("--archive", type=Path, required=True)
    checker.add_argument("--expected-sha256", required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "build":
            build(args)
        else:
            manifest, _ = inspect_package(args.archive, args.expected_sha256, args.target)
            print(json.dumps(dict(component=manifest["component"], target=manifest["target"],
                                  integrity_verified=True, runtime_admitted=False)))
    except (ValueError, OSError, RuntimeError, tarfile.TarError, subprocess.SubprocessError) as error:
        parser.exit(1, f"media_build_failed: {error}\n")


if __name__ == "__main__":
    main()
