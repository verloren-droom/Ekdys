import { existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../", import.meta.url));

try {
  if (!existsSync(join(repository, "sdk/ts/node_modules/rolldown"))) {
    throw new Error("Install shared SDK dependencies from the repository root with npm ci --prefix sdk/ts --ignore-scripts.");
  }
  if (!existsSync(join(repository, "sdk/ts/dist/ekdys-sdk.js"))) {
    await import("../sdk/ts/build.mjs");
  }
  const { previewOptions, previewPlugin } = await import("../sdk/ts/tools/preview.mjs");
  const { project, target } = previewOptions(process.argv.slice(2));
  await previewPlugin(resolve(project ?? "."), {
    target,
    packager: repository,
    buildDirectory: join(repository, "apps/ekdys-client/build"),
  });
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
