"""Exercise the packaged desktop preview using the SDK's request/receipt order."""
import asyncio
import json
from pathlib import Path
import struct
import sys

from scripts import ROOT


async def expect(stream, expected):
    while line := await stream.readline():
        if line.startswith((b"ekdys-", b"preview-")):
            if line.rstrip() != expected:
                raise RuntimeError(f"Expected {expected!r}, received {line!r}")
            return
    raise RuntimeError(f"Desktop preview closed before {expected!r}")


async def check(executable):
    fixture = ROOT / "tests/fixtures/plugins/widget-js"
    manifest = json.loads((fixture / "plugin.json").read_bytes())
    manifest.update(target="client", permissions=[],
                    contributions=[{"type": "ui.navigation", "label": "Counter"}])
    metadata = json.dumps(manifest).encode()
    source = (fixture / "plugin.js").read_bytes()

    def frame(script):
        return struct.pack(">III", len(metadata), len(script), 0) + metadata + script

    child = await asyncio.create_subprocess_exec(
        executable, "--plugin-preview", cwd=executable.parent,
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
    )
    try:
        async with asyncio.timeout(30):
            await expect(child.stdout, b"ekdys-preview-v1")
            for build, receipt in (
                (frame(source), b"preview-ready"),
                (bytes(12), b"preview-error"),
                (frame(b"invalid syntax"), b"preview-error"),
                (frame(source.replace(b"Increment", b"Add")), b"preview-ready"),
            ):
                child.stdin.write(build)
                await child.stdin.drain()
                await expect(child.stdout, receipt)
            child.stdin.close()
            if await child.wait():
                raise RuntimeError(f"Desktop preview exited with {child.returncode}")
    finally:
        if child.returncode is None:
            child.kill()
            await child.wait()
    print("Desktop preview opened, handled build and script errors, refreshed and exited.")


if __name__ == "__main__":
    asyncio.run(check(Path(sys.argv[1]).resolve(strict=True)))
