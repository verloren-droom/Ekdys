import { chmod, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { dts } from "rolldown-plugin-dts";
import { compile, bundle } from "./build-tools.mjs";

const root = fileURLToPath(new URL("./", import.meta.url));
if (import.meta.main && process.argv.length !== 2) {
  throw new Error("usage: node build.mjs");
}

// These directories contain only this build's generated SDK outputs.
await rm(new URL(".build/sdk/", import.meta.url), { recursive: true, force: true });
await rm(new URL("dist/", import.meta.url), { recursive: true, force: true });
await mkdir(new URL("dist/", import.meta.url), { recursive: true });
compile("tsconfig.json");
await bundle({ input: `${root}.build/sdk/index.js` }, {
  file: `${root}dist/ekdys-sdk.js`, format: "es", sourcemap: false, comments: { jsdoc: false },
});
await bundle({
  input: `${root}.build/sdk/index.d.ts`,
  plugins: [dts({ dtsOnly: true, generator: "oxc", tsconfig: false })],
}, { file: `${root}dist/ekdys-sdk.d.ts`, format: "es", sourcemap: false });
// Declaration bundling drops per-module lib directives, including banners.
// Preserve the existing transfer APIs' standard AbortSignal type dependency.
const declarations = new URL("dist/ekdys-sdk.d.ts", import.meta.url);
await writeFile(declarations, '/// <reference lib="dom" />\n' + await readFile(declarations, "utf8"));
await bundle({
  input: `${root}tools/plugin.mjs`,
  platform: "node",
  external: ["rolldown", "../dist/ekdys-sdk.js"],
}, { file: `${root}dist/ekdys-plugin.mjs`, format: "es", codeSplitting: false, sourcemap: false });
await chmod(new URL("dist/ekdys-plugin.mjs", import.meta.url), 0o755);
