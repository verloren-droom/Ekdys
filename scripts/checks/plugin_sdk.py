"""Verify a packaged TypeScript plugin SDK in an isolated consumer."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import tarfile
import tempfile

from scripts import ROOT
from scripts.ekdys_tools.plugin_archive import resource_packs
from scripts.ekdys_tools.processes import run_process_group


PUBLIC_FILES = (
    "dist/ekdys-sdk.js", "dist/ekdys-sdk.d.ts", "dist/ekdys-plugin.mjs", "README.md",
    *(f"dist/{file.stem}.js" for file in (ROOT / "sdk/ts/src").glob("*.ts") if file.name != "index.ts"),
)
PROBE = """import { attachments, locales, utf8Bytes, type PluginHandler } from "@ekdys/plugin-sdk";
const handle: PluginHandler = () => ({ capability: "host.echo", payload: utf8Bytes("汉") });
const labels = { en: "Tasks", zh: "任务", "zh-Hant": "任務" };
if (handle(null).payload !== 3 || !locales.isTag("zh-Hant-TW") ||
    locales.match("zh-Hant-TW", labels) !== "任務" || attachments.partCount(1153) !== 2) {
  throw new Error("SDK consumer failed");
}
"""


def verify(archive):
    with tempfile.TemporaryDirectory() as isolated:
        consumer = Path(isolated)
        env = {**os.environ, "npm_config_userconfig": os.devnull}

        def run(args, cwd, *, expected=0):
            _, code, outlived = run_process_group(
                args, lambda process: process.wait(timeout=60), cwd=cwd, env=env,
            )
            if code != expected or outlived:
                raise RuntimeError(f"{args[0]} failed or left running children")

        expected = sorted(f"package/{name}" for name in (*PUBLIC_FILES, "package.json", "LICENSE"))
        with tarfile.open(archive, "r:gz") as package:
            members = package.getmembers()
            if sorted(m.name for m in members) != expected or not all(m.isfile() for m in members):
                raise ValueError("unexpected SDK archive contents")

        (consumer / "package.json").write_text('{"private":true,"type":"module"}\n')
        (consumer / "probe.mts").write_text(PROBE)
        run(["npm", "install", "--prefer-offline", "--ignore-scripts", "--no-audit", "--no-fund",
             str(archive)], consumer)
        run(["node", str(ROOT / "node_modules/typescript/bin/tsc"), "--strict", "--module",
             "nodenext", "--target", "es2022", "probe.mts"], consumer)
        run(["node", "probe.mjs"], consumer)
        tool = consumer / "node_modules/.bin/ekdys-plugin"
        path = consumer / "package.json"
        metadata = dict(name="org.example.tasks", version="1.2.3", description="团队任务", author="示例团队")
        options = [arg for key, value in metadata.items() for arg in ("--" + key, value)]
        run(["node", str(tool), "init", *options], consumer)
        project = json.loads(path.read_bytes())
        if (project["scripts"]["check"] != "ekdys-plugin check"
                or project["scripts"]["dev"] != "ekdys-plugin dev"
                or any(project[key] != value for key, value in metadata.items())):
            raise ValueError("Plugin initialization omitted the preview command or shared metadata")
        run(["node", str(tool), "init", "--target", "server", "--language", "js"], consumer)
        run(["node", str(tool), "build"], consumer, expected=1)
        if (consumer / "dist").exists():
            raise ValueError("an unfinished plugin produced output")
        for target, entry in (("client", "plugin.ts"), ("server", "plugin.js")):
            source = consumer / "src" / target
            manifest = json.loads((source / "plugin.json").read_text(encoding="utf-8"))
            if (set(manifest) - {"formatVersion", "apiVersion", "permissions", "contributions"}
                    or manifest["formatVersion"] != 1 or manifest["apiVersion"] != 1 or manifest["permissions"]
                    or set(path.name for path in source.iterdir()) != {
                        "plugin.json", entry, f"preview{Path(entry).suffix}", "resources", "i18n"}
                    or (source / f"preview{Path(entry).suffix}").read_text() != 'import "./plugin.js";\n'
                    or (source / entry).stat().st_size
                    or any(any((source / name).iterdir()) for name in ("resources", "i18n"))):
                raise ValueError("plugin initialization must create an empty target")
            script = ('import { i18n } from "./i18n/messages.js";\n'
                      'Object.assign(globalThis, { handle: () => i18n.select("zh-Hans-CN").title });\n')
            if target == "client":
                script += ('import { resources } from "@ekdys/plugin-sdk";\n'
                           'Object.assign(globalThis, { message: () => resources.load("message.txt", { type: "text" }) });\n')
            (source / entry).write_text(script, encoding="utf-8")
            for locale, title in (("en", "Tasks"), ("zh", "任务")):
                folder = source / "i18n" / locale
                folder.mkdir()
                (folder / "workspace.json").write_text(
                    json.dumps({"title": title, "count": "{n:int}"}), encoding="utf-8",
                )
        resource = b"hello from the exported plugin"
        (consumer / "src/client/resources/message.txt").write_bytes(resource)
        (consumer / "src/client/resources/unused.txt").write_bytes(b"unused")
        run(["npm", "run", "check"], consumer)
        if (consumer / "dist").exists():
            raise ValueError("source check produced a distribution")
        run(["npm", "run", "build"], consumer)
        (consumer / "translations.mts").write_text(
            'import { widgets, resources, type ResourceLoadOptions } from "@ekdys/plugin-sdk";\n'
            'import { events, storage, clipboard, media, plugins, peers, type PeerClient } from "@ekdys/plugin-sdk";\n'
            'const input = { id: 1, revision: 2, inputRevision: 1, action: "save", value: "" };\n'
            'const request: string = storage.request(input);\n'
            'const lookup: string = events.request({ operation: "lookup", id: 1, key: "a".repeat(32) });\n'
            'const channel = clipboard.bind(async () => ({ error: "permission_denied" }));\n'
            'const paste: Promise<string | null> = channel.read();\n'
            'const copy: Promise<void> = channel.write("text");\n'
            'const packet = peers.request({ mode: "connect", peerSha256: "a".repeat(64),\n'
            '  scope: "dev.test.peer", data: new Uint8Array() });\n'
            'const message = peers.decodeRequest(packet);\n'
            'const worker = peers.bindWorker(text => text);\n'
            'const reply: Promise<Uint8Array> = worker.exchange(message);\n'
            'const timed = { ...message, timeoutMs: 100 };\n'
            'const cancellable = { ...message, signal: new AbortController().signal };\n'
            'const client = peers.bind(async request => ({ result: JSON.stringify(request) }));\n'
            'client.exchange(timed);\n'
            'client.exchange(cancellable);\n'
            '// @ts-expect-error the host owns worker deadlines\n'
            'worker.exchange(timed);\n'
            '// @ts-expect-error the host owns worker cancellation\n'
            'worker.exchange(cancellable);\n'
            '// @ts-expect-error a worker cannot accept arbitrary client options\n'
            'const ordinary: PeerClient = worker;\n'
            'widgets.register(({ state }) => ({ state, view: { text: "Ready", actions: [] } }));\n'
            'events.register({ id: "notify", topic: "message", handle: event => ({action: "show", value: event.topic}) });\n'
            'plugins.register((input: string) => input);\n'
            'media.preview({ record: "clip", revision: "1", profile: "pcm" });\n'
            '// @ts-expect-error handlers return synchronous widget output\n'
            'widgets.register(async () => ({ state: null, view: { text: "Ready", actions: [] } }));\n'
            '// @ts-expect-error upload offsets must be numbers\n'
            'storage.uploadRequest({ operation: "append", id: 1, uploadId: 2, offset: "0", value: "" });\n'
            '// @ts-expect-error publication requires the selected view and action\n'
            'events.request({ operation: "publish", id: 1, key: "a".repeat(32) });\n'
            '// @ts-expect-error the clipboard accepts text only\n'
            'channel.write(123);\n'
            'const bytes: Uint8Array | null = resources.load("input.bin", { type: "bytes", offset: 2, length: 8 });\n'
            'const text: string | null = resources.load("message.txt", { type: "text" });\n'
            'const whole: Uint8Array | null = resources.load("input.bin");\n'
            'declare const options: ResourceLoadOptions;\n'
            'const selected: Uint8Array | string | null = resources.load("input.bin", options);\n'
            '// @ts-expect-error unsupported format\n'
            'resources.load("message.txt", { type: "html" });\n'
            '// @ts-expect-error byte ranges use numbers\n'
            'resources.load("input.bin", { offset: "2" });\n'
            'import { i18n } from "./src/client/i18n/messages.js";\n'
            'const label: string = i18n.base.count({n: 1});\n'
            'widgets.localize(i18n, text => {\n'
            '  // @ts-expect-error unknown widget display field\n'
            '  text("page.tilte", "title");\n'
            '  // @ts-expect-error placeholders require an explicit formatter\n'
            '  text("page.title", "count");\n'
            '  // @ts-expect-error unknown message\n'
            '  text("text", "missing");\n'
            '  return {text: text("text", m => m.count({n: 2})),\n'
            '    actions: [{id:"open", label:text("action.open", "title")}]};\n'
            '});\n'
            '// @ts-expect-error incorrect named parameter type\n'
            'i18n.base.count({n: "1"});\n'
            '// @ts-expect-error missing translation\n'
            'i18n.base.missing;\n')
        run(["node", str(ROOT / "node_modules/typescript/bin/tsc"), "--strict", "--module",
             "nodenext", "--target", "es2022", "--noEmit", "translations.mts"], consumer)
        local = consumer / "dist/org.example.tasks-v1.2.3"
        if set(path.name for path in local.iterdir()) != {"client", "server", "release"}:
            raise ValueError("local export should produce installable directories and archives")
        receipts = json.loads((local / "release/checksums.json").read_bytes())
        if receipts["plugin"] != metadata["name"] or [item["target"] for item in receipts["packages"]] != ["client", "server"]:
            raise ValueError("the local build omitted a plugin archive")
        run(["npm", "run", "build"], consumer)
        for item in receipts["packages"]:
            asset = local / "release" / item["asset"]
            if hashlib.sha256(asset.read_bytes()).hexdigest() != item["archiveSha256"]:
                raise ValueError("the archive digest changed between identical builds")
        # A finished package is for installation. Reject it before launching a desktop client.
        run(["node", str(tool), "dev", "--project", str(local / "client")], consumer, expected=1)
        run(["node", str(tool), "build", "--replace", "--output", "src"], consumer, expected=1)
        project["repository"] = {"type": "git", "url": "git+https://github.com/example/tools.git#release=my-plugin"}
        path.write_text(json.dumps(project), encoding="utf-8")
        run(["npm", "run", "build"], consumer)
        exported = consumer / "dist/my-plugin-v1.2.3"
        run(["npm", "run", "build"], consumer)
        run(["node", str(tool), "build"], consumer, expected=1)
        run(["node", str(tool), "build", "--output", "custom output"], consumer)
        if (consumer / "custom output/release/checksums.json").read_bytes() != (
                exported / "release/checksums.json").read_bytes():
            raise ValueError("plugin output changed between identical builds")
        (consumer / "src/server/resources/message.txt").write_bytes(resource)
        shared = consumer / "resources"
        shared.mkdir()
        (shared / "message.txt").write_bytes(resource)
        previous = (exported / "release/checksums.json").read_bytes()
        run(["node", str(tool), "build", "--replace"], consumer, expected=1)
        if (exported / "release/checksums.json").read_bytes() != previous:
            raise ValueError("failed plugin build replaced the existing output")
        (shared / "message.txt").unlink()
        (consumer / "src/server/resources/message.txt").unlink()
        run(["node", str(tool), "build", "--replace"], consumer)
        receipt = json.loads((exported / "release/checksums.json").read_text())
        if [item["target"] for item in receipt["packages"]] != ["client", "server"]:
            raise ValueError("the plugin export omitted a release target")
        for item in receipt["packages"]:
            target = item["target"]
            directory = exported / target
            built = json.loads((directory / "plugin.json").read_bytes())
            if (built["formatVersion"] != 1 or built["apiVersion"] != 1
                    or built["name"] != metadata["name"] or built["target"] != target or built["main"] != "plugin.js"
                    or built["repository"] != "https://github.com/example/tools#release=my-plugin"
                    or any(built[key] != metadata[key] for key in ("version", "author", "description"))
                    or "dependencies" in built):
                raise ValueError("The built manifest did not use the project metadata")
            with tarfile.open(exported / "release" / item["asset"], "r:gz") as package:
                packs = list(resource_packs(built))
                expected = ["plugin.json", "plugin.js", *packs]
                if package.getnames() != expected or any(
                        package.extractfile(name).read() != (directory / name).read_bytes() for name in expected):
                    raise ValueError("the archive differs from the local plugin files")
            if target == "client" and b"".join((directory / name).read_bytes() for name in packs) != resource:
                raise ValueError("the plugin export omitted the client resource")
        script = exported / "client/plugin.js"
        run(["node", "--input-type=module", "-e",
             "await import(process.argv[1]); if (globalThis.handle() !== '任务') process.exit(1)",
             script.as_uri()], consumer)
        settings = consumer / "src/client/plugin.json"
        original = settings.read_bytes()
        settings.write_text(json.dumps({**json.loads(original), "description": "Duplicate"}))
        run(["npm", "run", "build"], consumer, expected=1)
        settings.write_bytes(original)
        window = consumer / "preview_client.py"
        shutil.copyfile(ROOT / "tests/fixtures/plugins/test/preview_client.py", window)
        window.chmod(0o700)
        env["EKDYS_CLIENT"] = str(window)
        run(["npm", "run", "dev"], consumer)
        server = consumer / "src/server"
        metadata = server / "plugin.json"
        manifest = json.loads(metadata.read_bytes())
        manifest["contributions"] = [{"type": "ui.administration"}]
        manifest["permissions"] = [{"capability": "host.app.handle", "scope": "self",
                                    "purpose": "Manage test records", "required": True}]
        metadata.write_text(json.dumps(manifest), encoding="utf-8")
        (consumer / "src/client/labels.js").write_text('export const label = "first";')
        (server / "plugin.js").write_text('globalThis.handle = () => "production";')
        (server / "preview.js").write_text(
            'import { label } from "../client/labels.js";'
            'globalThis.handle = () => label;')
        env["EKDYS_TEST_SERVER_PREVIEW"] = "1"
        run(["npm", "run", "dev", "--", "--target", "server"], consumer)
        run(["node", str(tool), "build", "--replace"], consumer)
        production = (exported / "server/plugin.js").read_bytes()
        if b"production" not in production or b"second" in production:
            raise ValueError("server export retained preview-only data")
        (server / "plugin.js").write_text('import "./preview.js";')
        run(["node", str(tool), "build", "--replace"], consumer, expected=1)
        if production != (exported / "server/plugin.js").read_bytes():
            raise ValueError("a preview import replaced the production package")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="SDK .tgz to verify")
    args = parser.parse_args()
    verify(args.archive.resolve())


if __name__ == "__main__":
    main()
