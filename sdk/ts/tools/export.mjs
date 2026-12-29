import { isUtf8 } from "node:buffer";
import { mkdir, mkdtemp, opendir, realpath, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join, relative, sep } from "node:path";
import { Script } from "node:vm";
import { MAX_MANIFEST_BYTES, plugins } from "../dist/ekdys-sdk.js";
import { packageSha256, writeArchive } from "./archive.mjs";
import { withCleanup } from "./errors.mjs";
import { info, readBytes } from "./files.mjs";
import { projectTargets } from "./project.mjs";
import { isPack, packs, prepareResources } from "./resources.mjs";

export const maxScriptBytes = 1024 * 1024;

export function releaseSlug({ name, repository }) {
  return repository?.startsWith("https://github.com/") ? repository.split("#release=")[1] : name;
}

export function releaseAsset(manifest) {
  return `${releaseSlug(manifest)}-${manifest.target}-v${manifest.version}.tar.gz`;
}

async function readManifest(directory) {
  const manifest = await readBytes(join(directory, "plugin.json"), MAX_MANIFEST_BYTES);
  const parsed = plugins.parseManifest(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(manifest));
  return { manifest, parsed };
}

// A directory has unique filenames. Checking the canonical pack range and
// counting its members detects gaps without retaining a list of all packs.
async function verifyFiles(folder, expected, invalid, packCount = 0) {
  let found = 0;
  for await (const file of await opendir(folder)) {
    if (!file.isFile()) throw invalid;
    if (file.name === ".DS_Store" || expected.delete(file.name)) continue;
    if (!isPack(file.name, packCount)) throw invalid;
    found++;
  }
  if (expected.size || found !== packCount) throw invalid;
}

async function previousBuild(output, replace) {
  const existing = await info(output, { bigint: true });
  if (!existing) return;
  const invalid = new Error(`Choose a new output directory or replace a previous plugin build: ${output}`);
  if (!replace || !existing.isDirectory()) throw invalid;
  const assets = new Set(["checksums.json"]);
  let release;
  for await (const item of await opendir(output)) {
    if (item.isFile() && item.name === ".DS_Store") continue;
    if (!item.isDirectory()) throw invalid;
    const folder = join(output, item.name);
    if (item.name === "release") {
      release = folder;
      continue;
    }
    if (!projectTargets.includes(item.name)) throw invalid;
    const { parsed } = await readManifest(folder);
    if (parsed.target !== item.name) throw invalid;
    const total = parsed.resources?.reduce((sum, entry) => sum + entry.bytes, 0) ?? 0;
    const count = total ? Math.ceil(total / parsed.resourcePacks.bytes) : 0;
    await verifyFiles(folder, new Set(["plugin.json", parsed.main]), invalid, count);
    assets.add(releaseAsset(parsed));
  }
  if (!release || assets.size < 2) throw invalid;
  await verifyFiles(release, assets, invalid);
  return existing;
}

export async function publish(output, expected, build) {
  const parent = dirname(output);
  await mkdir(parent, { recursive: true });
  const temporary = await mkdtemp(join(parent, ".ekdys-plugin-"));
  const staging = join(temporary, "output");
  const previous = join(temporary, "previous");
  let saved = false;
  return withCleanup(async () => {
    await mkdir(staging);
    const result = await build(staging);
    const current = await info(output, { bigint: true });
    if (current?.dev !== expected?.dev || current?.ino !== expected?.ino) {
      throw new Error(`Build output changed: ${output}`);
    }
    try {
      if (expected) {
        await rename(output, previous);
        saved = true;
        // Check the actual displaced directory before allowing recursive cleanup.
        const moved = await previousBuild(previous, true);
        if (moved?.dev !== expected.dev || moved.ino !== expected.ino) {
          throw new Error(`Build output changed: ${output}`);
        }
      }
      await rename(staging, output);
    } catch (error) {
      if (saved) {
        try {
          await rename(previous, output);
          saved = false;
        } catch (restore) {
          throw new AggregateError([error, restore], `Could not restore the previous build saved at ${previous}`);
        }
      }
      throw error;
    }
    saved = false;
    return result;
  }, async () => {
    if (!saved) await rm(temporary, { recursive: true, force: true });
  });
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
  return previousBuild(output, replace);
}

export async function writePackage(directory, { manifest, resources, parsed }, source, archive) {
  const files = { "plugin.json": manifest, [parsed.main]: source };
  for (const [name, data] of Object.entries(files)) {
    await writeFile(join(directory, name), data, { flag: "wx" });
  }
  return {
    packageSha256: packageSha256(manifest, source),
    archiveSha256: await writeArchive(archive, files, undefined, {
      length: resources.length, large: resources.large,
      parts: () => packs(directory, resources.length, resources.bytes),
    }),
  };
}

// Preserve the compiled script and manifest bytes when repacking a build.
export async function packDirectory(directory, output, packBytes) {
  const { manifest, parsed } = await readManifest(directory);
  const filename = join(directory, parsed.main);
  const source = await readBytes(filename, maxScriptBytes);
  if (!isUtf8(source)) throw new Error(`Invalid UTF-8 in ${parsed.main}`);
  new Script(source.toString("utf8"), { filename });
  const digests = await publish(output, undefined, async staging => {
    const prepared = await prepareResources(directory, parsed, { original: manifest, output: staging, packBytes });
    return writePackage(staging, prepared, source, join(staging, "ekdys-plugin.tar.gz"));
  });
  return { sha256: digests.packageSha256, archiveSha256: digests.archiveSha256 };
}
