"""Pack the built TypeScript plugin SDK and verify it in an offline consumer."""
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
PUBLIC_FILES = ("dist/ekdys-sdk.js", "dist/ekdys-sdk.d.ts", "README.md")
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
        env = {**os.environ, "npm_config_cache": str(consumer / ".npm"),
               "npm_config_userconfig": os.devnull}

        def run(args, cwd):
            _, code, outlived = run_process_group(
                args, lambda process: process.wait(timeout=60), cwd=cwd, env=env,
            )
            if code or outlived:
                raise RuntimeError(f"{args[0]} failed or left running children")

        (stage / "dist").mkdir()
        for name in PUBLIC_FILES:
            shutil.copyfile(SDK / name, stage / name)
        shutil.copyfile(ROOT / "LICENSE", stage / "LICENSE")
        manifest = json.loads((SDK / "package.json").read_text())
        del manifest["scripts"], manifest["devDependencies"]
        (stage / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
        run(["npm", "pack", "--ignore-scripts", "--offline"], stage)
        archive, = stage.glob("*.tgz")
        expected = sorted(f"package/{name}" for name in (*PUBLIC_FILES, "package.json", "LICENSE"))
        with tarfile.open(archive, "r:gz") as package:
            members = package.getmembers()
            if sorted(m.name for m in members) != expected or not all(m.isfile() for m in members):
                raise ValueError("unexpected SDK archive contents")

        (consumer / "package.json").write_text('{"private":true,"type":"module"}\n')
        (consumer / "probe.mts").write_text(PROBE)
        run(["npm", "install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund",
             str(archive)], consumer)
        run(["node", str(SDK / "node_modules/typescript/bin/tsc"), "--strict", "--module",
             "nodenext", "--target", "es2022", "probe.mts"], consumer)
        run(["node", "probe.mjs"], consumer)
        return archive.replace(output / archive.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="directory for the verified .tgz")
    args = parser.parse_args()
    print(pack(args.output.resolve()))


if __name__ == "__main__":
    main()
