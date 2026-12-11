import { mkdir, mkdtemp, readFile, rename, rm } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { compile } from "../sdk/ts/build-tools.mjs";
import { buildPlugin } from "../sdk/ts/tools/build.mjs";

const root = fileURLToPath(new URL("./", import.meta.url));
const selection = await readFile(join(root, "packages.txt"), "utf8");
const packages = selection.trim().split(/\r?\n/u);
const plugins = new Set(packages.map(path => path.split("/")[0]));
const requested = process.argv.slice(2);
if (requested.some(name => !plugins.has(name))) {
  throw new Error("Select a first-party plugin from plugins/packages.txt.");
}

for (const plugin of requested.length ? new Set(requested) : plugins) {
  const project = join(root, plugin);
  compile(join(project, "tsconfig.json"));
  const { check } = await import(`./${plugin}/test/build.mjs`);
  const output = join(project, "dist");
  await mkdir(output, { recursive: true });
  const scratch = await mkdtemp(join(output, ".build-"));
  try {
    const built = join(scratch, "package");
    await buildPlugin(project, { output: built, check });
    const targets = packages.filter(path => path.startsWith(`${plugin}/`))
      .map(path => path.split("/")[2]);
    for (const name of [...targets, "release"]) {
      const destination = join(output, name);
      // Each selected directory contains only products of this build.
      await rm(destination, { recursive: true, force: true });
      await rename(join(built, name), destination);
    }
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}
