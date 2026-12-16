import { isUtf8 } from "node:buffer";
import { mkdir, mkdtemp, readdir, realpath, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join, relative, sep } from "node:path";
import { MAX_MANIFEST_BYTES, parseManifest } from "../dist/ekdys-sdk.js";
import { packageSha256, writeArchive } from "./archive.mjs";
import { info, readBytes } from "./files.mjs";
import { prepareResources, verifiedResources } from "./resources.mjs";

export const maxScriptBytes = 1024 * 1024;

async function previousBuild(output, replace) {
  const existing = await info(output);
  if (!existing) return false;
  const invalid = new Error(`Choose a new output directory or replace a previous plugin build: ${output}`);
  if (!replace || !existing.isDirectory()) throw invalid;
  let targets = 0;
  for (const item of await readdir(output, { withFileTypes: true })) {
    if (item.isFile() && item.name === ".DS_Store") continue;
    if (!item.isDirectory()) throw invalid;
    const entries = await readdir(join(output, item.name), { withFileTypes: true });
    if (item.name === "release") {
      if (entries.some(file => !file.isFile() ||
          !/^(?:checksums\.json|[a-z0-9-]+-(?:client|server)-v\d+\.\d+\.\d+\.tar\.gz|\.DS_Store)$/u.test(file.name))) {
        throw invalid;
      }
      continue;
    }
    const allowed = ["plugin.json", "plugin.js", "resources.bin", ".DS_Store"];
    if (!["client", "server"].includes(item.name) ||
        entries.some(file => !file.isFile() || !allowed.includes(file.name)) ||
        !entries.some(file => file.name === "plugin.json") || !entries.some(file => file.name === "plugin.js")) {
      throw invalid;
    }
    targets++;
  }
  if (!targets) throw invalid;
  return true;
}

export async function publish(output, replace, build) {
  const parent = dirname(output);
  await mkdir(parent, { recursive: true });
  const temporary = await mkdtemp(join(parent, ".ekdys-plugin-"));
  const staging = join(temporary, "output");
  const previous = join(temporary, "previous");
  let saved = false;
  try {
    await mkdir(staging);
    const result = await build(staging);
    if (await previousBuild(output, replace)) {
      await rename(output, previous);
      saved = true;
    }
    try {
      await rename(staging, output);
    } catch (error) {
      if (saved) {
        try {
          await rename(previous, output);
          saved = false;
        } catch (restore) {
          throw new Error(`Previous build saved at ${previous}`, { cause: restore });
        }
      }
      throw error;
    }
    saved = false;
    return result;
  } finally {
    if (!saved) await rm(temporary, { recursive: true, force: true });
  }
}

export async function checkDestination(project, output, replace) {
  const root = await realpath(project);
  let parent = dirname(output);
  while (!await info(parent)) {
    const next = dirname(parent);
    if (next === parent) throw new Error(`Output root is unavailable: ${parent}`);
    parent = next;
  }
  const candidate = join(await realpath(parent), relative(parent, output));
  const [first] = relative(root, candidate).toLowerCase().split(sep);
  if (!first || first === "src" || first === "resources") throw new Error("Choose an output outside the plugin sources.");
  await previousBuild(output, replace);
}

export async function writePackage(directory, { manifest, resources, parsed }, source, archive) {
  const files = { "plugin.json": manifest, [parsed.entry]: source };
  if (resources.length) files["resources.bin"] = resources;
  for (const [name, data] of Object.entries(files)) {
    await writeFile(join(directory, name), data, { flag: "wx" });
  }
  if (archive) {
    return {
      packageSha256: packageSha256(manifest, source),
      archiveSha256: await writeArchive(archive, files),
    };
  }
}

// Package an already compiled JS or Lua entry without rewriting its identity.
export async function packDirectory(directory, output) {
  const manifest = await readBytes(join(directory, "plugin.json"), MAX_MANIFEST_BYTES);
  const parsed = parseManifest(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(manifest));
  const source = await readBytes(join(directory, parsed.entry), maxScriptBytes);
  if (!isUtf8(source)) throw new Error(`Invalid UTF-8 in ${parsed.entry}`);
  const prepared = parsed.resources
    ? { parsed, manifest, resources: await verifiedResources(directory, parsed) }
    : await prepareResources(directory, parsed, undefined, manifest);
  const digests = await publish(output, false, staging =>
    writePackage(staging, prepared, source, join(staging, "ekdys-plugin.tar.gz")));
  return { sha256: digests.packageSha256, archiveSha256: digests.archiveSha256 };
}
