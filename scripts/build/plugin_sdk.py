"""Pack the built TypeScript plugin SDK and verify it in an isolated consumer."""
import argparse
import json
import os
from pathlib import Path
import shutil
import tarfile
import tempfile

from scripts import ROOT
from scripts.ekdys_tools.processes import run_process_group


SDK = ROOT / "sdk/ts"
PUBLIC_FILES = (
    "dist/ekdys-sdk.js", "dist/ekdys-sdk.d.ts", "dist/ekdys-plugin.mjs", "README.md",
)
PACKAGING_FILES = (
    "scripts/__init__.py", "scripts/build/__init__.py", "scripts/build/plugin.py",
    "scripts/build/plugin_release.py", "scripts/ekdys_tools/__init__.py",
    "scripts/ekdys_tools/plugin_archive.py",
)
PROBE = """import {
  attachmentPartCount, createLanguageTable, languageAlternatives, utf8Bytes, type PluginHandler,
} from "@ekdys/plugin-sdk";
const handle: PluginHandler = () => ({ capability: "host.echo", payload: utf8Bytes("汉") });
const languages = createLanguageTable("en", { en: { title: "Tasks" }, zh: { title: "任务" } });
const labels = languageAlternatives(languages, messages => messages.title);
if (handle(null).payload !== 3 || labels["zh"] !== "任务" || attachmentPartCount(1153) !== 2) {
  throw new Error("SDK consumer failed");
}
"""


def pack(output):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as staging, tempfile.TemporaryDirectory() as isolated:
        stage = Path(staging)
        consumer = Path(isolated)
        env = {**os.environ, "npm_config_userconfig": os.devnull}

        def run(args, cwd, *, expected=0):
            _, code, outlived = run_process_group(
                args, lambda process: process.wait(timeout=60), cwd=cwd, env=env,
            )
            if code != expected or outlived:
                raise RuntimeError(f"{args[0]} failed or left running children")

        for base, files in ((SDK, PUBLIC_FILES), (ROOT, PACKAGING_FILES)):
            for name in files:
                destination = stage / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(base / name, destination)
        shutil.copyfile(ROOT / "LICENSE", stage / "LICENSE")
        manifest = json.loads((SDK / "package.json").read_text())
        del manifest["scripts"], manifest["devDependencies"]
        (stage / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
        run(["npm", "pack", "--ignore-scripts", "--offline"], stage)
        archive, = stage.glob("*.tgz")
        expected = sorted(f"package/{name}" for name in (*PUBLIC_FILES, *PACKAGING_FILES, "package.json", "LICENSE"))
        with tarfile.open(archive, "r:gz") as package:
            members = package.getmembers()
            if sorted(m.name for m in members) != expected or not all(m.isfile() for m in members):
                raise ValueError("unexpected SDK archive contents")

        (consumer / "package.json").write_text('{"private":true,"type":"module"}\n')
        (consumer / "probe.mts").write_text(PROBE)
        run(["npm", "install", "--prefer-offline", "--ignore-scripts", "--no-audit", "--no-fund",
             str(archive)], consumer)
        run(["node", str(SDK / "node_modules/typescript/bin/tsc"), "--strict", "--module",
             "nodenext", "--target", "es2022", "probe.mts"], consumer)
        run(["node", "probe.mjs"], consumer)
        tool = consumer / "node_modules/.bin/ekdys-plugin"
        run(["node", str(tool), "init"], consumer)
        if json.loads((consumer / "package.json").read_text())["scripts"]["dev"] != "ekdys-plugin dev":
            raise ValueError("Client plugin initialization omitted the preview command")
        run(["node", str(tool), "init", "--target", "server", "--language", "js"], consumer)
        run(["node", str(tool), "build"], consumer, expected=1)
        if (consumer / "dist").exists():
            raise ValueError("an unfinished plugin produced output")
        for target, entry in (("client", "plugin.ts"), ("server", "plugin.js")):
            source = consumer / "src" / target
            manifest = json.loads((source / "plugin.json").read_text(encoding="utf-8"))
            if (manifest["target"] != target or manifest["permissions"]
                    or set(path.name for path in source.iterdir()) != {
                        "plugin.json", entry, "resources", "languages"}
                    or (source / entry).stat().st_size
                    or any(any((source / name).iterdir()) for name in ("resources", "languages"))):
                raise ValueError("plugin initialization must create an empty target")
            (source / entry).write_text(
                'Object.assign(globalThis, { handle: () => EKDYS_LANGUAGES.catalogs.zh.title });\n', encoding="utf-8",
            )
            (source / "languages/index.json").write_text('{"fallback":"en","languages":["en","zh"]}', encoding="utf-8")
            for locale, title in (("en", "Tasks"), ("zh", "任务")):
                (source / f"languages/{locale}.json").write_text(
                    json.dumps(dict(locale=locale, messages=dict(title=title))), encoding="utf-8",
                )
        resource = b"hello from the exported plugin"
        (consumer / "src/client/resources/message.txt").write_bytes(resource)
        run(["node", str(tool), "build"], consumer)
        local = consumer / "dist/dev.example.my-plugin-v0.1.0"
        if set(path.name for path in local.iterdir()) != {"client", "server"}:
            raise ValueError("local export should produce two installable target directories")
        # A finished package is for installation. Reject it before launching a desktop client.
        run(["node", str(tool), "dev", "--project", str(local / "client")], consumer, expected=1)
        run(["node", str(tool), "build", "--replace", "--output", "src"], consumer, expected=1)
        for target in ("client", "server"):
            path = consumer / "src" / target / "plugin.json"
            manifest = json.loads(path.read_text(encoding="utf-8"))
            manifest["repository"] = "https://github.com/example/my-plugin#release=my-plugin"
            path.write_text(json.dumps(manifest), encoding="utf-8")
        run(["node", str(tool), "build"], consumer)
        exported = consumer / "dist/my-plugin-v0.1.0"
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
            with tarfile.open(exported / "release" / item["asset"], "r:gz") as package:
                expected = ["plugin.json", "plugin.js", *(["resources.bin"] if target == "client" else [])]
                if package.getnames() != expected or any(
                        package.extractfile(name).read() != (directory / name).read_bytes() for name in expected):
                    raise ValueError("the archive differs from the local plugin files")
            if target == "client" and (directory / "resources.bin").read_bytes() != resource:
                raise ValueError("the plugin export omitted the client resource")
        script = exported / "client/plugin.js"
        run(["node", "--input-type=module", "-e",
             "await import(process.argv[1]); if (globalThis.handle() !== '任务') process.exit(1)",
             script.as_uri()], consumer)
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
        return archive.replace(output / archive.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="directory for the verified .tgz")
    args = parser.parse_args()
    print(pack(args.output.resolve()))


if __name__ == "__main__":
    main()
