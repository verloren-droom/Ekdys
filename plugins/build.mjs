import { readFile } from "node:fs/promises";

const selection = await readFile(new URL("packages.txt", import.meta.url), "utf8");
const packages = selection.trim().split("\n");
const plugins = new Set(packages.map(path => path.split("/")[0]));
for (const plugin of plugins) {
  await import(new URL(`${plugin}/build.mjs`, import.meta.url));
}
