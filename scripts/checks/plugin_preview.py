"""Exercise the packaged desktop preview using the SDK's request/receipt order."""
import asyncio
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import sys
import tempfile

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

    def frame(script, header=metadata, resources=b""):
        return struct.pack(">IIQ", len(header), len(script), len(resources)) + header + script + resources

    # Text crosses the first boundary, the video header straddles the second.
    # Valid bytes follow the video so a range must respect the resource's end.
    block = 64 * 1024
    video = (ROOT / "tests/fixtures/media/playback.mp4").read_bytes()
    files = {"sample.txt": b"a" * block + b"b" * (block - 8), "video.mp4": video, "z.txt": b"z"}
    payload = b"".join(files.values())
    index = b"".join(hashlib.sha256(payload[i:i + block]).digest() for i in range(0, len(payload), block))
    packed = json.dumps({
        **manifest,
        "resources": [{"name": name, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
                      for name, data in files.items()],
        "resourcePacks": {"bytes": block, "indexSha256": hashlib.sha256(index).hexdigest()},
    }).encode()
    read = b'''
    if (__ekdysResources.load("sample.txt", {type: "text", offset: 65535, length: 2}) !== "ab")
        throw Error("resource_read_failed");
    ''' + source
    player = source + b'''
    const counter = globalThis.handle;
    globalThis.handle = input => {
        const result = counter(input);
        result.payload.view.media = {resource: "video.mp4"};
        return result;
    };
    '''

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
                ("build failure", frame(b"", b""), b"preview-error"),
                ("damaged pack", frame(read, packed, payload[:-1] + b"c"), b"preview-error"),
                ("cross-pack read", frame(read, packed, payload), b"preview-ready"),
                ("missing media", frame(player, metadata), b"preview-error"),
                ("plugin-supplied length", frame(player.replace(b'"video.mp4"', b'"video.mp4", bytes: 1'),
                                                  packed, payload), b"preview-error"),
                ("media recovery", frame(player, packed, payload), b"preview-ready"),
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
