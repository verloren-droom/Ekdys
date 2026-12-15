import { runPython } from "./python.mjs";
import { lstat, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseManifest } from "../dist/ekdys-sdk.js";
import { bundleScript } from "./bundle.mjs";
import { fileInfo, loadLanguages, localizeNavigation, readJson } from "./languages.mjs";

async function findEntry(directory, name) {
  const ts = join(directory, name + ".ts");
  const js = join(directory, name + ".js");
  const [typescript, javascript] = await Promise.all([ts, js].map(fileInfo));
  if (typescript && javascript) throw new Error(`${directory}: choose either ${name}.ts or ${name}.js`);
  if (typescript) return { input: ts, size: typescript.size };
  if (javascript) return { input: js, size: javascript.size };
}

export async function locateTarget(project, target) {
  const directory = join(project, "src", target);
  const manifestPath = join(directory, "plugin.json");
  const [manifest, entry] = await Promise.all([fileInfo(manifestPath), findEntry(directory, "plugin")]);
  if (!manifest && !entry) return undefined;
  if (!manifest) throw new Error(`${manifestPath}: missing plugin manifest`);
  if (!entry) throw new Error(`${directory}: provide a plugin.ts or plugin.js entry`);
  return { directory, manifestPath, ...entry };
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

export async function compileTarget(project, { input, directory, languages }, { preview = false, onInputs } = {}) {
  if (preview) {
    const entry = await findEntry(directory, "preview");
    if (entry && !entry.size) throw new Error(`${entry.input}: implement the preview entry before running dev`);
    input = entry?.input ?? input;
  }
  return bundleScript({
    input, cwd: project, platform: "neutral",
    transform: { define: languages ? { EKDYS_LANGUAGES: JSON.stringify(languages) } : {} },
  }, files => {
    if (!preview && files.some(path => /^src[/\\](client|server)[/\\]preview\.[jt]s$/i.test(relative(project, path)))) {
      throw new Error("A production plugin cannot import a preview entry.");
    }
    onInputs?.(files);
  });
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
      await check?.({
        target, script: code, languages, manifest: parsed,
        preview: () => compileTarget(project, files, { preview: true }),
      });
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
  runPython(["-E", "-B", "-m", ...args], { cwd: packager, stdio: "inherit" });
}
