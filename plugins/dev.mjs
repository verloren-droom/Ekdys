import { existsSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../", import.meta.url));
const build = join(repository, "apps/ekdys-client/build");
function localBundle(mode) {
  switch (process.platform) {
    case "darwin": return join(build, "macos/Build/Products", mode, "Ekdys.app/Contents/MacOS/Ekdys");
    case "linux": return join(build, "linux", process.arch, mode.toLowerCase(), "bundle/Ekdys");
    case "win32": return join(build, "windows", process.arch, "runner", mode, "Ekdys.exe");
  }
}

try {
  if (!existsSync(join(repository, "sdk/ts/node_modules/rolldown"))) {
    throw new Error("Install shared SDK dependencies from the repository root with npm ci --prefix sdk/ts --ignore-scripts.");
  }
  if (!existsSync(join(repository, "sdk/ts/dist/ekdys-sdk.js"))) {
    await import("../sdk/ts/build.mjs");
  }
  const { previewPlugin } = await import("../sdk/ts/tools/preview.mjs");
  await previewPlugin(process.cwd(), {
    packager: repository,
    localClient: ["Debug", "Release"].map(localBundle).find(path => path && existsSync(path)),
  });
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
