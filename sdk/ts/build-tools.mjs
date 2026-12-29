// Development helpers shared by the SDK build and its consumer checks.
export { compile } from "./tools/check.mjs";
import { withCleanup } from "./tools/errors.mjs";
import { existsSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("./", import.meta.url));

// Derive the private module list from source so stale build outputs cannot enter a package.
export const runtimeFiles = readdirSync(root + "src").filter(name => name.endsWith(".ts") && name !== "index.ts")
  .map(name => "dist/" + name.slice(0, -3) + ".js").sort();

export async function ensureSdk() {
  if (!existsSync(new URL("../../node_modules/rolldown/", import.meta.url))) {
    throw new Error("Install shared SDK dependencies from the repository root with npm ci --ignore-scripts.");
  }
  const { buildSdk } = await import("./build.mjs");
  await buildSdk({ ifNeeded: true });
}

export async function bundle(options, output) {
  const { rolldown } = await import("rolldown");
  const build = await rolldown(options);
  return withCleanup(() => build.write(output), () => build.close());
}
