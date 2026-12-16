// Development helpers shared by the SDK build and its consumer checks.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("./", import.meta.url));

export async function ensureSdk() {
  if (!existsSync(`${root}node_modules/rolldown`)) {
    throw new Error("Install shared SDK dependencies from the repository root with npm ci --prefix sdk/ts --ignore-scripts.");
  }
  if (!existsSync(`${root}dist/ekdys-sdk.js`) || !existsSync(`${root}dist/ekdys-sdk.d.ts`)) {
    await import("./build.mjs");
  }
}

export function compile(project, extra = []) {
  const result = spawnSync(process.execPath, [
    "node_modules/typescript/bin/tsc", "-p", project, ...extra,
  ], { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`TypeScript failed: ${project}`);
}

export async function bundle(options, output) {
  const { rolldown } = await import("rolldown");
  const build = await rolldown(options);
  try {
    await build.write(output);
  } finally {
    await build.close();
  }
}
