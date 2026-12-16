import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ensureSdk } from "../sdk/ts/build-tools.mjs";

const repository = fileURLToPath(new URL("../", import.meta.url));

try {
  await ensureSdk();
  const { previewOptions, previewPlugin } = await import("../sdk/ts/tools/preview.mjs");
  const { project, target } = previewOptions(process.argv.slice(2));
  await previewPlugin(resolve(project ?? "."), {
    target,
    buildDirectory: join(repository, "apps/ekdys-client/build"),
  });
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
