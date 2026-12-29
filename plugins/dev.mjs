import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { formatError } from "../sdk/ts/tools/errors.mjs";
import { ensureSdk } from "../sdk/ts/build-tools.mjs";

Error.stackTraceLimit = Infinity;
const repository = fileURLToPath(new URL("../", import.meta.url));

try {
  await ensureSdk();
  const { targetOptions } = await import("../sdk/ts/tools/project.mjs");
  const { previewPlugin } = await import("../sdk/ts/tools/preview.mjs");
  const { project, target } = targetOptions(process.argv.slice(2));
  await previewPlugin(resolve(project ?? "."), {
    target,
    buildDirectory: join(repository, "apps/ekdys-client/build"),
  });
} catch (error) {
  console.error(formatError(error));
  process.exitCode = 1;
}
