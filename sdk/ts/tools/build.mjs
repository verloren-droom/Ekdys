import { spawnSync } from "node:child_process";
import { lstat, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseManifest } from "../dist/ekdys-sdk.js";
import { bundleScript } from "./bundle.mjs";
import { fileInfo, loadLanguages, localizeNavigation, readJson } from "./languages.mjs";

export async function locateTarget(project, target) {
  const directory = join(project, "src", target);
  const manifestPath = join(directory, "plugin.json");
  const ts = join(directory, "plugin.ts");
  const js = join(directory, "plugin.js");
  const [manifestFile, typescript, javascript] = await Promise.all([manifestPath, ts, js].map(fileInfo));
  if (!manifestFile && !typescript && !javascript) return undefined;
  if (!manifestFile) throw new Error(`${manifestPath}: missing plugin manifest`);
  if (Boolean(typescript) === Boolean(javascript)) {
    throw new Error(`${directory}: provide exactly one plugin.ts or plugin.js entry`);
  }
  const input = typescript ? ts : js;
  return { directory, manifestPath, input, size: (typescript ?? javascript).size };
}

export async function readTarget(project, target) {
  const files = await locateTarget(project, target);
  if (!files) return undefined;
  const { directory, manifestPath, input, size } = files;
  if (!size) throw new Error(`${input}: implement the entry before building`);
  const manifest = await readJson(manifestPath);
  const languages = await loadLanguages(join(directory, "languages"));
  localizeNavigation(manifest, languages);
  const rendered = JSON.stringify(manifest, null, 2) + "\n";
  const parsed = parseManifest(rendered);
  if (parsed.entry !== "plugin.js" || parsed.target !== target) {
    throw new Error(`${manifestPath}: expected target ${target} and plugin.js entry`);
  }
  return { directory, rendered, parsed, input, languages };
}

export function compileTarget(project, { input, languages }, { preview = false, onInputs } = {}) {
  return bundleScript({
    input, cwd: project, platform: "neutral",
    transform: { define: {
      EKDYS_PREVIEW: preview ? "true" : "false",
      ...(languages && { EKDYS_LANGUAGES: JSON.stringify(languages) }),
    } },
  }, onInputs);
}

export async function buildPlugin(project, {
  output, replace = false, check, expectedTargets, packager = fileURLToPath(new URL("../", import.meta.url)),
} = {}) {
  const targets = (await Promise.all(["client", "server"].map(target => readTarget(project, target))))
    .filter(Boolean);
  if (!targets.length) throw new Error("No plugin targets found in src/client or src/server.");
  if (expectedTargets && (targets.length !== expectedTargets.length ||
      targets.some(({ parsed }) => !expectedTargets.includes(parsed.target)))) {
    throw new Error("Plugin targets do not match plugins/packages.txt.");
  }
  const [{ parsed: first }] = targets;
  if (targets.some(({ parsed }) => ["id", "publisher", "version", "repository"].some(field => parsed[field] !== first[field]))) {
    throw new Error("Release targets must share an ID, publisher, version and repository.");
  }
  const slug = first.repository?.startsWith("https://github.com/")
    ? first.repository.split("#release=")[1] : undefined;
  const destination = resolve(project, output ?? join("dist", `${slug ?? first.id}-v${first.version}`));
  const existing = await lstat(destination).catch(error => {
    if (error.code !== "ENOENT") throw error;
  });
  if (existing && (!replace || !existing.isDirectory())) throw new Error(`Choose a new output directory: ${destination}`);
  if (existing) {
    const protectedDirectories = [project, join(project, "src"), ...targets.map(({ directory }) => directory)];
    const paths = await Promise.all([destination, ...protectedDirectories].map(path => realpath(path)));
    if (paths.slice(1).includes(paths[0])) throw new Error("Choose an output directory outside the plugin sources.");
  }

  const scratch = await mkdtemp(join(tmpdir(), "ekdys-plugin-"));
  try {
    const argumentsForTargets = [];
    for (const files of targets) {
      const { directory, rendered, parsed, languages } = files;
      const { target } = parsed;
      const code = await compileTarget(project, files);
      await check?.({ target, script: code, languages, manifest: parsed });
      const script = join(scratch, `${target}.js`);
      const selectedManifest = join(scratch, `${target}.json`);
      await writeFile(script, code, { flag: "wx" });
      await writeFile(selectedManifest, rendered, { flag: "wx" });
      argumentsForTargets.push("--target", directory, script, selectedManifest, join(project, "resources"));
    }
    exportArchives(packager, destination, argumentsForTargets, replace);
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}

function exportArchives(packager, destination, targets, replace) {
  const args = ["scripts.build.plugin_release", destination, ...targets];
  if (replace) args.push("--replace");
  runPython(packager, args);
}

export function runPython(packager, args, input) {
  const explicit = process.env.EKDYS_PYTHON;
  const launchers = explicit ? [[explicit]] : process.platform === "win32" ? [["py", "-3"], ["python"]] : [["python3"]];
  for (const [program, ...flags] of launchers) {
    const result = spawnSync(program, [...flags, "-E", "-B", "-m", ...args], {
      cwd: packager, windowsHide: true, input,
      stdio: input === undefined ? "inherit" : ["pipe", "pipe", "inherit"],
      maxBuffer: 4 + 16 * 1024 + 8 * 1024 * 1024,
    });
    if (result.error?.code === "ENOENT") continue;
    if (result.error) throw result.error;
    if (result.status !== 0) throw new Error("Plugin packaging failed.");
    return result.stdout;
  }
  throw new Error("Plugin packaging requires Python 3.11 or later.");
}
