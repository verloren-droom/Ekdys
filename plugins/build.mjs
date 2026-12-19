import { readFile } from "node:fs/promises";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { compile, ensureSdk } from "../sdk/ts/build-tools.mjs";

const root = fileURLToPath(new URL("./", import.meta.url));
const selection = await readFile(join(root, "packages.txt"), "utf8");
const packages = new Map();
for (const line of selection.trim().split(/\r?\n/u)) {
  const match = /^([a-z0-9]+(?:-[a-z0-9]+)*)\/dist\/(client|server)$/u.exec(line);
  if (!match) throw new Error(`Invalid target in plugins/packages.txt: ${line}`);
  const [, name, target] = match;
  const targets = packages.get(name) ?? [];
  if (targets.includes(target)) throw new Error(`Duplicate target in plugins/packages.txt: ${line}`);
  targets.push(target);
  packages.set(name, targets);
}
const requested = process.argv.slice(2).map(name => name === "." ? relative(root, process.cwd()) : name);
if (requested.some(name => !packages.has(name))) {
  throw new Error("Select a first-party plugin from plugins/packages.txt.");
}

await ensureSdk();
const { buildPlugin } = await import("../sdk/ts/tools/build.mjs");
for (const plugin of requested.length ? new Set(requested) : packages.keys()) {
  const project = join(root, plugin);
  const { check } = await import(`./${plugin}/test/build.mjs`);
  await buildPlugin(project, {
    beforeCompile: () => compile(join(project, "tsconfig.json")),
    output: "dist", replace: true, check, expectedTargets: packages.get(plugin),
  });
}
