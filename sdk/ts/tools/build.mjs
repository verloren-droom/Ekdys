import { mkdir, writeFile } from "node:fs/promises";
import { join, relative, resolve, sep } from "node:path";
import { bundleScript } from "./bundle.mjs";
import { checkDestination, maxScriptBytes, publish, releaseAsset, releaseSlug, writePackage } from "./export.mjs";
import { fileInfo, jsonBytes, readJson } from "./files.mjs";
import { readCatalog } from "./catalog.mjs";
import { localizeNavigation, messageModule, writeDeclarations } from "./messages.mjs";
import { projectTargets, readProject, targetManifest } from "./project.mjs";
import { plugins } from "../dist/ekdys-sdk.js";
import { checkTypes } from "./check.mjs";
import { checkResources, prepareResources, sameSelection } from "./resources.mjs";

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
  const parsed = plugins.parseManifest(JSON.stringify(manifest));
  await writeDeclarations(catalog, translations);
  return { directory, input, catalog, parsed };
}

export async function previewEntry({ directory, input }) {
  const entry = await findEntry(directory, "preview");
  if (entry && !entry.size) throw new Error(`${entry.input}: implement the preview entry before running dev`);
  return entry?.input ?? input;
}

export async function compileTarget(project, files, { preview, onInputs } = {}) {
  const { catalog } = files;
  const input = preview ?? files.input;
  const { code, selected } = await bundleScript({
    input, cwd: project, platform: "neutral",
    plugins: catalog ? [messageModule(catalog)] : [],
  }, files => {
    if (!preview && files.some(path => {
      const [src, target, name, extra] = relative(project, path).toLowerCase().split(sep);
      return src === "src" && projectTargets.includes(target) && !extra && /^preview\.[jt]s$/.test(name);
    })) {
      throw new Error("A production plugin cannot import a preview entry.");
    }
    onInputs?.(files);
  });
  if (!code.length || Buffer.byteLength(code) > maxScriptBytes) {
    throw new Error(`Expected a nonempty script of at most ${maxScriptBytes} bytes.`);
  }
  return { code, selected };
}

async function readTargets(project, selected) {
  const metadata = await readProject(project);
  const targets = [];
  for (const target of selected ? [selected] : projectTargets) {
    const files = await readTarget(project, target, metadata);
    if (files) targets.push(files);
  }
  if (!targets.length) throw new Error(selected ? `No plugin target found in src/${selected}.` :
    `No plugin targets found in ${projectTargets.map(name => "src/" + name).join(" or ")}.`);
  return { metadata, targets };
}

async function validateEntries(project, targets, previews) {
  const inputs = new Set();
  for (const files of targets) {
    inputs.add(files.input);
    if (previews) {
      files.preview = await previewEntry(files);
      inputs.add(files.preview);
    }
  }
  await checkTypes(project, [...inputs]);
}

export async function checkPlugin(project, { target } = {}) {
  const { targets } = await readTargets(project, target);
  await validateEntries(project, targets, true);
  const shared = join(project, "resources");
  for (const files of targets) {
    const { selected } = await compileTarget(project, files);
    await checkResources(files.directory, files.parsed, { shared, selected });
    if (files.preview !== files.input) {
      const preview = await compileTarget(project, files, { preview: files.preview });
      if (!sameSelection(selected, preview.selected)) {
        await checkResources(files.directory, files.parsed, { shared, selected: preview.selected });
      }
    }
  }
  console.log(`Checked ${targets.map(files => files.parsed.target).join(", ")}.`);
}

export async function buildPlugin(project, { output, replace = false, check, expectedTargets, packBytes } = {}) {
  const { metadata, targets } = await readTargets(project);
  if (expectedTargets && (targets.length !== expectedTargets.length ||
      targets.some(({ parsed }) => !expectedTargets.includes(parsed.target)))) {
    throw new Error("Plugin targets do not match the requested targets.");
  }
  const { version } = metadata;
  const slug = releaseSlug(metadata);
  const destination = resolve(project, output ?? join("dist", `${slug}-v${version}`));
  const previous = await checkDestination(project, destination, replace);
  await validateEntries(project, targets, Boolean(check));
  await publish(destination, previous, async staging => {
    const release = join(staging, "release");
    await mkdir(release);
    const packages = [];
    for (const input of targets) {
      const { target } = input.parsed;
      const { code, selected } = await compileTarget(project, input);
      const directory = join(staging, target);
      await mkdir(directory);
      const prepared = await prepareResources(input.directory, input.parsed, {
        shared: join(project, "resources"), selected, output: directory, packBytes,
      });
      await check?.({
        target, script: code, catalog: input.catalog, manifest: prepared.parsed,
        preview: async () => input.input === input.preview ? code :
          (await compileTarget(project, input, { preview: input.preview })).code,
      });
      const asset = releaseAsset(input.parsed);
      const digests = await writePackage(directory, prepared, Buffer.from(code), join(release, asset));
      packages.push({ target, asset, ...digests });
    }
    await writeFile(join(release, "checksums.json"), jsonBytes({ plugin: slug, version, packages }));
  });
  console.log(`Built ${destination}`);
}
