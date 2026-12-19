"""Exercise the packaged desktop preview using the SDK's request/receipt order."""
import asyncio
import json
import os
from pathlib import Path
import re
import struct
import sys

from scripts import ROOT


async def read_receipt(stream):
    while line := await stream.readline():
        if line.startswith((b"ekdys-", b"preview-")):
            receipt = line.strip()
            return receipt if re.fullmatch(rb"[a-z0-9-]{1,40}", receipt) else b"unknown"
    return b"EOF"


async def diagnostics(stream):
    last = None
    async for line in stream:
        sys.stderr.buffer.write(line)
        if re.fullmatch(rb"[a-z][a-z0-9_]{1,80}", line.strip()):
            last = line.strip().decode()
    return last


async def check(executable):
    fixture = ROOT / "tests/fixtures/plugins/widget-js"
    manifest = json.loads((fixture / "plugin.json").read_bytes())
    manifest.update(target="client", permissions=[],
                    contributions=[{"type": "ui.navigation", "label": "Counter"}])
    metadata = json.dumps(manifest).encode()
    source = (fixture / "plugin.js").read_bytes()

    settings = json.dumps({**manifest, "target": "server",
                           "contributions": [{"type": "ui.administration"}]}).encode()
    administration = b"""
    globalThis.handle = ({request, record}) => {
      if (request.action !== "admin" || request.source !== "administrator") throw Error();
      const describe = JSON.parse(request.value).operation === "describe";
      const page = {title: "Test", labels: {}, operations: [{id: "list", label: "List"}],
        sections: [{label: "Users", icon: "people", actions: ["list"], rows: []}]};
      if (describe) return {dataVersion: 1, description: page};
      if (!record) return {dataVersion: 1, operation: "transform", record: "test:settings"};
      return {dataVersion: 1, value: null, response: JSON.stringify({entries: []})};
    };
    """

    def frame(script, header=metadata):
        return struct.pack(">III", len(header), len(script), 0) + header + script

    child = await asyncio.create_subprocess_exec(
        executable, "--plugin-preview", cwd=executable.parent,
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
    )
    errors = asyncio.create_task(diagnostics(child.stderr))
    phase = "launch"
    expected = b"ekdys-preview-v2"
    actual = None
    try:
        async with asyncio.timeout(30):
            for phase, build, expected in (
                ("launch", None, b"ekdys-preview-v2"),
                ("initial render", frame(source), b"preview-ready"),
                ("build failure", bytes(12), b"preview-error"),
                ("script failure", frame(b"invalid syntax"), b"preview-error"),
                ("reload", frame(source.replace(b"Increment", b"Add")), b"preview-ready"),
                ("administration", frame(administration, settings), b"preview-ready"),
                ("read-only description", frame(administration.replace(b"description: page", b'description: page, value: "write"'),
                                                settings), b"preview-error"),
                ("invalid list", frame(administration.replace(b"entries: []", b"entries: 0"),
                                       settings), b"preview-error"),
                ("settings recovery", frame(administration, settings), b"preview-ready"),
            ):
                actual = None
                if build is not None:
                    child.stdin.write(build)
                    await child.stdin.drain()
                actual = await read_receipt(child.stdout)
                if actual == b"EOF":
                    await child.wait()
                if actual != expected:
                    raise RuntimeError(f"Expected {expected!r}, received {actual!r}")
            phase = "shutdown"
            child.stdin.close()
            if await child.wait():
                raise RuntimeError(f"Desktop preview exited with {child.returncode}")
    finally:
        if child.returncode is None:
            child.kill()
        await child.wait()
        diagnostic = await errors
        failure = sys.exc_info()[0]
        if failure and os.environ.get("GITHUB_ACTIONS"):
            print(f"::error::Desktop preview {phase} failed ({failure.__name__}), "
                  f"expected {expected!r}, received {actual!r}, exit {child.returncode}, code {diagnostic}")
    print("Desktop preview opened, handled build and script errors, refreshed and exited.")


if __name__ == "__main__":
    asyncio.run(check(Path(sys.argv[1]).resolve(strict=True)))
