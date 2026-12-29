#!/usr/bin/env python3
"""Stand in for the window in the isolated SDK consumer and edit its sources."""
import hashlib
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import sys


def read_build():
    lengths = struct.unpack(">IIQ", sys.stdin.buffer.read(16))
    return tuple(sys.stdin.buffer.read(size) for size in lengths)


def receive(expected):
    parts = read_build()
    if parts != expected:
        raise ValueError(f"Unexpected preview build of lengths {tuple(map(len, parts))}")
    print("preview-ready" if any(parts) else "preview-error", flush=True)


def server_preview(root):
    print("ekdys-preview-v2", flush=True)
    manifest, script, resources = read_build()
    metadata = json.loads(manifest)
    if (metadata["formatVersion"] != 1 or metadata["apiVersion"] != 1
            or metadata["target"] != "server" or metadata["permissions"]
            or metadata["contributions"] != [{"type": "ui.administration"}]
            or b"first" not in script or b"production" in script):
        raise ValueError("expected an isolated preview of the administration entry")
    print("preview-ready", flush=True)
    (root / "src/client/labels.js").write_text('export const label = "second";')
    updated, script, assets = read_build()
    if updated != manifest or assets != resources or b"second" not in script:
        raise ValueError("server preview did not reload its imported module")
    print("preview-ready", flush=True)


def player_preview(preview):
    clip = preview.parent / "resources/clip.m4a"
    script = None
    for tail in (b"b", b"c"):
        data = b"a" * (64 * 1024) + tail
        clip.write_bytes(data)
        if script is None:
            preview.write_text('import { media, widgets } from "@ekdys/plugin-sdk"; '
                               'widgets.register(({ state }) => ({ state, view: { '
                               'text: "", actions: [], media: media.player("clip.m4a") } }));')
        manifest, source, resources = read_build()
        if script is not None and source != script:
            raise ValueError("Changing media replaced the preview script")
        script = source
        entry = {"name": clip.name, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        if resources != data or json.loads(manifest)["resources"] != [entry]:
            raise ValueError("The preview did not select the current media bytes")
        print("preview-ready", flush=True)
    # Execute the SDK bundle without a resource reader. Mounting only declares the player.
    invoke = b"""
    const result = globalThis.handle({ widgetVersion: 1, state: null, event: null, granted: [] });
    console.log(JSON.stringify(result.payload.view.media));
    """
    player = json.loads(subprocess.check_output(["node", "-"], input=script + invoke, timeout=5))
    if player != {"resource": clip.name}:
        raise ValueError("The player must select only the packaged resource")


def main():
    if sys.argv[1:] != ["--plugin-preview"]:
        raise ValueError("Expected the dedicated desktop preview entry point")
    root = Path(__file__).parent
    if os.environ.get("EKDYS_TEST_SERVER_PREVIEW"):
        return server_preview(root)
    output = root / "dist/my-plugin-v1.2.3/client"
    exported_script = output / "plugin.js"
    packs = sorted(output.glob("resources-*.bin"), key=lambda path: int(path.stem.split("-")[1]))
    original = ((output / "plugin.json").read_bytes(), exported_script.read_bytes(),
                b"".join(part.read_bytes() for part in packs))
    failed = (b"", b"", b"")
    entry = root / "src/client/plugin.ts"
    code = entry.read_bytes()
    entry.write_bytes(b"")
    print("ekdys-preview-v2", flush=True)
    receive(failed)
    entry.write_bytes(code + b'\nconst incorrect: number = "wrong";\n')
    receive(failed)
    entry.write_bytes(code)
    receive(original)

    settings = entry.with_name("plugin.json")
    initial = settings.read_bytes()
    modified = json.loads(initial)
    del modified["contributions"]
    settings.write_text(json.dumps(modified))
    receive(failed)
    settings.write_bytes(initial)
    receive(original)

    # Neither saving unchanged source nor writing to a server target should
    # replace the live widget. Include an editor's atomic rename.
    temporary = entry.with_suffix(".tmp")
    temporary.write_bytes(code)
    temporary.replace(entry)
    (root / "src/server/plugin.js").write_bytes(b"server only")
    if select.select([sys.stdin.buffer], [], [], 0.5)[0]:
        raise ValueError("Unchanged client output triggered a refresh")

    dependency = root / "shared.ts"
    dependency.write_bytes(b"export const label = ;")
    preview = entry.with_name("preview.ts")
    preview.write_bytes(b'import { label } from "../../shared.ts"; Object.assign(globalThis, { handle: () => label });')
    receive(failed)
    dependency.write_bytes(b'export const label = "preview-only";')
    manifest, script, resources = read_build()
    if "resources" in json.loads(manifest) or resources or b"preview-only" not in script or b"Tasks" in script:
        raise ValueError("Fixing the imported module did not restore the preview")
    print("preview-ready", flush=True)
    types = root / "shared-types" / "tag.ts"
    types.parent.mkdir()
    types.write_text("export type Tag = number;")
    preview.write_text('import type { Tag } from "../../shared-types/tag"; '
                       'const tag: Tag = "typed"; Object.assign(globalThis, { handle: () => tag });')
    receive(failed)
    # A type-only dependency has no emitted code and is invisible to the bundler.
    types.write_text("export type Tag = string;")
    _, script, _ = read_build()
    if b"typed" not in script:
        raise ValueError("Fixing a type-only dependency did not restore the preview")
    print("preview-ready", flush=True)
    player_preview(preview)
    duplicate = entry.with_name("preview.js")
    duplicate.write_bytes(b"globalThis.handle = () => 1;")
    receive(failed)
    duplicate.unlink()
    preview.unlink()
    receive(original)

    project = root / "package.json"
    previous = project.read_bytes()
    changes = {"version": "2.0.0", "description": "更新简介", "author": "更新署名"}
    project.write_text(json.dumps({**json.loads(previous), **changes}))
    manifest, script, resources = read_build()
    if json.loads(manifest) != {**json.loads(original[0]), **changes} or (script, resources) != original[1:]:
        raise ValueError("Project metadata did not update the live manifest")
    print("preview-ready", flush=True)
    project.write_bytes(previous)
    receive(original)

    language = root / "src/client/i18n/zh/workspace.json"
    previous = language.read_bytes()
    messages = json.loads(previous)
    messages["title"] = "Changed"
    language.write_text(json.dumps(messages), encoding="utf-8")
    manifest, script, resources = read_build()
    if b"Changed" not in manifest or b"Changed" not in script or resources != original[2]:
        raise ValueError("Language change did not update the title and script")
    print("preview-ready", flush=True)
    language.write_bytes(previous)
    receive(original)

    shared = root / "resources"
    duplicate = shared / "message.txt"
    duplicate.write_bytes(b"conflict")
    receive(failed)
    duplicate.unlink()
    shared.rmdir()
    receive(original)
    shared.mkdir()
    duplicate.write_bytes(b"second conflict")
    receive(failed)
    duplicate.unlink()
    receive(original)

    resource = root / "src/client/resources/message.txt"
    resource.write_bytes(b"changed resource")
    manifest, script, resources = read_build()
    if manifest == original[0] or script != original[1] or resources != b"changed resource":
        raise ValueError("Resource change did not update the bundle and manifest")
    print("preview-ready", flush=True)
    resource.write_bytes(original[2])
    receive(original)

    # Changing a previously exported file must not become the next build input.
    exported_script.write_bytes(b"exported script")
    entry.write_bytes(code + b"\nObject.assign(globalThis, { updated: true });\n")
    manifest, script, resources = read_build()
    if manifest != original[0] or b"updated" not in script or resources != original[2]:
        raise ValueError("The preview did not reload the changed source")
    if exported_script.read_bytes() != b"exported script":
        raise ValueError("The preview overwrote an existing export")
    print("preview-ready", flush=True)


if __name__ == "__main__":
    main()
