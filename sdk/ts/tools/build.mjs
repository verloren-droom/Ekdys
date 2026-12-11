import { spawnSync } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseManifest } from "../dist/ekdys-sdk.js";
import { bundleScript } from "./bundle.mjs";
import { fileExists, loadLanguages, localizeNavigation, readJson } from "./languages.mjs";

export async function buildPlugin(project, { output, check } = {}) {
  const scratch = await mkdtemp(join(tmpdir(), "ekdys-plugin-"));
  try {
    const targets = [];
    let destination = output;
    for (const target of ["client", "server"]) {
      const directory = join(project, "src", target);
      const manifestPath = join(directory, "plugin.json");
      if (!await fileExists(manifestPath)) continue;
      const manifest = await readJson(manifestPath);
      const languages = await loadLanguages(join(directory, "languages"));
      localizeNavigation(manifest, languages);
      const rendered = JSON.stringify(manifest, null, 2) + "\n";
      const parsed = parseManifest(rendered);
      const [repository, slug] = manifest.repository?.split("#release=") ?? [];
      if (manifest.entry !== "plugin.js" || manifest.target !== target ||
          !repository?.startsWith("https://github.com/") || !slug) {
        throw new Error(`${manifestPath}: expected the directory target, plugin.js entry and GitHub #release=SLUG repository`);
      }
      const entry = join(directory, "plugin.ts");
      const input = await fileExists(entry) ? entry : join(directory, "plugin.js");
      const code = await bundleScript({
        input, cwd: project, platform: "neutral",
        ...(languages && { transform: { define: { EKDYS_LANGUAGES: JSON.stringify(languages) } } }),
      });
      await check?.({ target, script: code, languages, manifest: parsed });
      const script = join(scratch, `${target}.js`);
      await writeFile(script, code, { flag: "wx" });
      destination ??= join("dist", `${slug}-v${manifest.version}`);
      const selectedManifest = join(scratch, `${target}.json`);
      await writeFile(selectedManifest, rendered, { flag: "wx" });
      targets.push("--target", directory, script, selectedManifest, join(project, "resources"));
    }
    if (!targets.length) throw new Error("No plugin targets found in src/client or src/server.");
    const windows = process.platform === "win32";
    const python = process.env.EKDYS_PYTHON ?? (windows ? "py" : "python3");
    const pythonArgs = windows && python === "py" ? ["-3"] : [];
    const installed = fileURLToPath(new URL("../", import.meta.url));
    const packager = await fileExists(join(installed, "scripts/build/plugin_release.py"))
      ? installed : fileURLToPath(new URL("../../../", import.meta.url));
    const argumentsFor = executable => [
      ...(executable === "py" ? pythonArgs : []),
      "-E", "-B", "-m", "scripts.build.plugin_release", resolve(project, destination), ...targets,
    ];
    const spawnOptions = { cwd: packager, stdio: "inherit", windowsHide: true };
    let result = spawnSync(python, argumentsFor(python), spawnOptions);
    if (windows && python === "py" && result.error?.code === "ENOENT") {
      result = spawnSync("python", argumentsFor("python"), spawnOptions);
    }
    if (result.error?.code === "ENOENT") {
      throw new Error("Python 3.11 or later is required to export a plugin archive.");
    }
    if (result.error) throw result.error;
    if (result.status !== 0) throw new Error("Plugin export failed.");
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}
