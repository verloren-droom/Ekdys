import { createHash } from "node:crypto";
import { chmod, mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { compile, bundle, runtimeFiles } from "./build-tools.mjs";
import { withCleanup } from "./tools/errors.mjs";

const root = fileURLToPath(new URL("./", import.meta.url));
const cache = join(root, ".build");
const receipt = join(cache, "sdk.sha256");
const outputs = [...runtimeFiles, "dist/ekdys-sdk.js", "dist/ekdys-sdk.d.ts", "dist/ekdys-plugin.mjs"];

async function fingerprint(directory, files) {
  const hash = createHash("sha256");
  for (const file of files) {
    const data = await readFile(join(directory, file));
    hash.update(file + "\0" + data.length + "\0").update(data);
  }
  return hash.digest("hex");
}

async function sources() {
  const files = ["build.mjs", "build-tools.mjs", "tsconfig.json", "package.json", "../../package-lock.json"];
  for (const directory of ["src", "tools"]) {
    for (const name of await readdir(join(root, directory), { recursive: true })) {
      if (name.endsWith(".ts") || name.endsWith(".mjs")) files.push(join(directory, name));
    }
  }
  return fingerprint(root, files.sort());
}

async function current(inputs) {
  try {
    const saved = await readFile(receipt, "utf8");
    return saved.startsWith(inputs + "\n") && saved === inputs + "\n" + await fingerprint(root, outputs);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return false;
  }
}

async function compileSdk(directory) {
  const { dts } = await import("rolldown-plugin-dts");
  const generated = join(directory, "sdk");
  const dist = join(directory, "dist");
  await mkdir(dist);
  // Preserve ESM namespace imports until the plugin build knows which methods are used.
  await compile(join(root, "tsconfig.json"), { args: ["--outDir", dist, "--declarationDir", generated, "--removeComments"] });
  await rename(join(dist, "index.js"), join(dist, "ekdys-sdk.js"));
  const declarations = join(dist, "ekdys-sdk.d.ts");
  await bundle({
    cwd: directory, input: join(generated, "index.d.ts"),
    plugins: [dts({ dtsOnly: true, generator: "oxc", tsconfig: false })],
  }, { file: declarations, format: "es", sourcemap: false, codeSplitting: false });
  // Declaration bundling drops the transfer APIs' AbortSignal lib directive.
  await writeFile(declarations, '/// <reference lib="dom" />\n' + await readFile(declarations, "utf8"));
  const command = join(dist, "ekdys-plugin.mjs");
  await bundle({
    cwd: root, input: join(root, "tools/plugin.mjs"),
    platform: "node", external: ["rolldown", "../dist/ekdys-sdk.js"],
  }, { file: command, format: "es", codeSplitting: false, sourcemap: false });
  await chmod(command, 0o755);
}

// Concurrent builds never clear one another's inputs or the last working SDK.
// The receipt is published last, so a failed or interrupted write is rebuilt.
export async function buildSdk({ ifNeeded = false } = {}) {
  const inputs = await sources();
  if (ifNeeded && await current(inputs)) return;
  await mkdir(cache, { recursive: true });
  const directory = await mkdtemp(join(cache, "sdk-"));
  await withCleanup(async () => {
    await compileSdk(directory);
    const result = inputs + "\n" + await fingerprint(directory, outputs);
    if (inputs !== await sources()) throw new Error("SDK sources changed during compilation");
    await mkdir(join(root, "dist"), { recursive: true });
    for (const output of outputs) await rename(join(directory, output), join(root, output));
    const staged = join(directory, "receipt");
    await writeFile(staged, result);
    await rename(staged, receipt);
    if (!await current(inputs)) throw new Error("SDK outputs changed during publication");
  }, () => rm(directory, { recursive: true, force: true }));
}

if (import.meta.main) {
  if (process.argv.length !== 2) throw new Error("usage: node build.mjs");
  await buildSdk();
}
