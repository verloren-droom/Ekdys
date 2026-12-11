// Development helpers shared by the SDK build and its consumer checks.
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { rolldown } from "rolldown";

const root = fileURLToPath(new URL("./", import.meta.url));

export function compile(project, extra = []) {
  const result = spawnSync(process.execPath, [
    "node_modules/typescript/bin/tsc", "-p", project, ...extra,
  ], { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`TypeScript failed: ${project}`);
}

export async function bundle(options, output) {
  const build = await rolldown(options);
  try {
    await build.write(output);
  } finally {
    await build.close();
  }
}
