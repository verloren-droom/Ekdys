import { mkdir, writeFile } from "node:fs/promises";
import { join, relative, resolve } from "node:path";
import { bundleScript } from "./bundle.mjs";
import { checkDestination, maxScriptBytes, publish, writePackage } from "./export.mjs";
import { fileInfo, jsonBytes, readJson } from "./files.mjs";
import { readCatalog } from "./catalog.mjs";
import { localizeNavigation, messageModule, writeDeclarations } from "./messages.mjs";
import { readProject, targetManifest } from "./project.mjs";
import { parseManifest } from "../dist/ekdys-sdk.js";
import { prepareResources } from "./resources.mjs";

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

export async function readTarget(project, target, metadata) {
  const files = await locateTarget(project, target);
  if (!files) return undefined;
  const { directory, manifestPath, input, size } = files;
  if (!size) throw new Error(`${input}: implement the entry before building or previewing`);
  const manifest = targetManifest(metadata, target, await readJson(manifestPath));
  const translations = join(directory, "i18n");
  const catalog = await readCatalog(translations);
  localizeNavigation(manifest, catalog);
  const parsed = parseManifest(JSON.stringify(manifest));
  if (input.endsWith(".ts")) await writeDeclarations(catalog, translations);
  return { directory, input, catalog, parsed };
}

export async function compileTarget(project, { input, directory, catalog }, { preview = false, onInputs } = {}) {
  if (preview) {
    const entry = await findEntry(directory, "preview");
    if (entry && !entry.size) throw new Error(`${entry.input}: implement the preview entry before running dev`);
    input = entry?.input ?? input;
  }
  const { code, selected } = await bundleScript({
    input, cwd: project, platform: "neutral",
    plugins: catalog ? [messageModule(catalog)] : [],
  }, files => {
    if (!preview && files.some(path => /^src[/\\](client|server)[/\\]preview\.[jt]s$/i.test(relative(project, path)))) {
      throw new Error("A production plugin cannot import a preview entry.");
    }
    onInputs?.(files);
  });
  if (!code.length || Buffer.byteLength(code) > maxScriptBytes) {
    throw new Error("Expected a nonempty script of at most 1 MiB.");
  }
  return { code, selected };
}

export async function buildPlugin(project, { output, replace = false, check, beforeCompile, expectedTargets } = {}) {
  const metadata = await readProject(project);
  const targets = [];
  for (const target of ["client", "server"]) {
    const files = await readTarget(project, target, metadata);
    if (files) targets.push(files);
  }
  if (!targets.length) throw new Error("No plugin targets found in src/client or src/server.");
  if (expectedTargets && (targets.length !== expectedTargets.length ||
      targets.some(({ parsed }) => !expectedTargets.includes(parsed.target)))) {
    throw new Error("Plugin targets do not match the requested targets.");
  }
  const { name, version, repository } = metadata;
  const slug = repository?.startsWith("https://github.com/") ? repository.split("#release=")[1] : name;
  const destination = resolve(project, output ?? join("dist", `${slug}-v${version}`));
  await checkDestination(project, destination, replace);
  await beforeCompile?.();
  await publish(destination, replace, async staging => {
    const release = join(staging, "release");
    await mkdir(release);
    const packages = [];
    for (const input of targets) {
      const { target } = input.parsed;
      const { code, selected } = await compileTarget(project, input);
      const prepared = await prepareResources(input.directory, input.parsed, { shared: join(project, "resources"), selected });
      await check?.({
        target, script: code, catalog: input.catalog, manifest: prepared.parsed,
        preview: async () => (await compileTarget(project, input, { preview: true })).code,
      });
      const directory = join(staging, target);
      await mkdir(directory);
      const asset = `${slug}-${target}-v${version}.tar.gz`;
      const digests = await writePackage(directory, prepared, Buffer.from(code), join(release, asset));
      packages.push({ target, asset, ...digests });
    }
    await writeFile(join(release, "checksums.json"), jsonBytes({ plugin: slug, version, packages }));
  });
  console.log(`Built ${destination}`);
}
