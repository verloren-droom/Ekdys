import { createHash } from "node:crypto";
import { open, opendir, statfs } from "node:fs/promises";
import { join } from "node:path";
import { MAX_MANIFEST_BYTES, RESOURCE_BLOCK_BYTES as block, plugins } from "../dist/ekdys-sdk.js";
import { withCleanup } from "./errors.mjs";
import { fileInfo, info, readBlocks } from "./files.mjs";
import { withProgress } from "./progress.mjs";

const sha256 = () => createHash("sha256");
const digestBytes = 32;
const digestPlaceholder = "0".repeat(2 * digestBytes);
const hashesPerPage = 4096 / digestBytes;
const defaultPackBytes = block * hashesPerPage;

export function packSize(value) {
  if (value === undefined) return undefined;
  const bytes = Number(value) * 1024 * 1024;
  if (!/^[1-9]\d*$/u.test(value) || !Number.isSafeInteger(bytes)) {
    throw new Error("--pack-size-mib requires a positive, exactly representable whole number of MiB.");
  }
  return bytes;
}

const packName = number => `resources-${number}.bin`;

export function isPack(name, count) {
  const number = Number(name.match(/\d+/u)?.[0]);
  return number < count && name === packName(number);
}

export function* packs(directory, total, bytes) {
  for (let offset = 0, number = 0; offset < total; offset += bytes, number++) {
    const name = packName(number);
    yield { name, path: join(directory, name), length: Math.min(bytes, total - offset) };
  }
}

export function sameSelection(first, second) {
  return first === second || (first !== undefined && second !== undefined &&
    first.size === second.size && first.isSubsetOf(second));
}

async function sourceEntries(directory, shared, selected) {
  const files = new Map();
  let declared = 0;
  for (const folder of [join(directory, "resources"), shared]) {
    if (!folder) continue;
    const metadata = await info(folder);
    if (!metadata) continue;
    if (!metadata.isDirectory()) throw new Error(`${folder}: expected source resources only`);
    for await (const item of await opendir(folder)) {
      const { name } = item;
      if (selected && !selected.has(name)) continue;
      if (!item.isFile() || files.has(name)) throw new Error(`${folder}: expected a distinct regular file: ${name}`);
      const path = join(folder, name);
      const bytes = (await fileInfo(path))?.size;
      if (!Number.isSafeInteger(bytes) || bytes <= 0) throw new Error(`${path}: invalid or empty resource`);
      // Stop a directory scan as soon as the declarations alone no longer fit.
      declared += Buffer.byteLength(JSON.stringify({ name, bytes, sha256: digestPlaceholder }));
      if (declared > MAX_MANIFEST_BYTES) throw new Error("Resource declarations exceed the manifest budget.");
      files.set(name, { name, path, bytes });
    }
  }
  return [...files.keys()].sort().map(name => files.get(name));
}

async function* chunks(inputs) {
  for (const { path, length } of inputs) yield* readBlocks(path, length, block);
}

// Each level retains one running hash. Finish a page as soon as its
// last child arrives, including each short final page.
function resourceIndex(length) {
  const levels = [];
  let count = Math.ceil(length / block);
  while (count > hashesPerPage) {
    levels.push({ hash: sha256(), remaining: count, used: 0 });
    count = Math.ceil(count / hashesPerPage);
  }
  const root = sha256();
  return {
    add(hash) {
      for (const level of levels) {
        level.hash.update(hash);
        level.remaining--;
        level.used++;
        if (level.remaining > 0 && level.used < hashesPerPage) return;
        hash = level.hash.digest();
        level.hash = sha256();
        level.used = 0;
      }
      root.update(hash);
    },
    digest: () => root.digest("hex"),
  };
}

// The same stream builds the logical digests, authenticated block index and
// output packs. At most one input and one output file are held at a time.
async function writePacks(entries, inputs, output, total, bytes, advance) {
  if (output) {
    const { bavail, bsize } = await statfs(output, { bigint: true });
    if (bavail * bsize < BigInt(total)) throw new Error("Insufficient space for plugin resources.");
  }
  const destinations = output && packs(output, total, bytes);
  const table = [];
  const index = resourceIndex(total);
  let file;
  let written = 0;
  let entryHash = sha256();
  let entryOffset = 0;
  let blockHash = sha256();
  async function closePack() {
    const current = file;
    file = undefined;
    await current?.close();
  }
  return withCleanup(async () => {
    for await (const data of chunks(inputs())) {
      let offset = 0;
      while (offset < data.length) {
        const entry = entries[table.length];
        if (!entry) throw new Error("Unexpected trailing resource data.");
        if (output && !file) file = await open(destinations.next().value.path, "wx", 0o600);
        const count = Math.min(data.length - offset, entry.bytes - entryOffset, block - written % block);
        const slice = data.subarray(offset, offset + count);
        if (file) await file.writeFile(slice);
        entryHash.update(slice);
        blockHash.update(slice);
        offset += count;
        entryOffset += count;
        written += count;
        if (entryOffset === entry.bytes) {
          const digest = entryHash.digest("hex");
          if (entry.sha256 && entry.sha256 !== digest) throw new Error(`Resource digest mismatch: ${entry.name}`);
          table.push({ name: entry.name, bytes: entry.bytes, sha256: digest });
          entryOffset = 0;
          entryHash = sha256();
        }
        if (written % block === 0 || written === total) {
          index.add(blockHash.digest());
          blockHash = sha256();
        }
        if (file && written % bytes === 0) await closePack();
      }
      advance(data.length);
    }
    if (written !== total) throw new Error("Missing resource data.");
    return { resources: table, resourcePacks: { bytes, indexSha256: index.digest() } };
  }, closePack);
}

async function resourcePlan(directory, manifest, { shared, selected, packBytes }) {
  const built = manifest.resources !== undefined;
  if (built && await info(join(directory, "resources"))) throw new Error("Choose either built or source resources.");
  const entries = built ? manifest.resources : await sourceEntries(directory, shared, selected);
  const length = entries.reduce((size, entry) => size + entry.bytes, 0);
  if (!Number.isSafeInteger(length)) throw new Error("Resource offsets cannot be represented exactly.");
  const bytes = packBytes ?? manifest.resourcePacks?.bytes ?? defaultPackBytes;
  if (!Number.isSafeInteger(bytes) || bytes <= 0 || bytes % block) throw new Error("Invalid resource pack size.");
  const inputs = built ? () => packs(directory, length, manifest.resourcePacks?.bytes)
    : () => entries.map(entry => ({ path: entry.path, length: entry.bytes }));
  return { built, entries, length, bytes, inputs };
}

export async function checkResources(directory, manifest, options = {}) {
  const { built, entries, length, bytes, inputs } = await resourcePlan(directory, manifest, options);
  if (!length) return;
  if (built) {
    for (const part of inputs()) {
      if ((await fileInfo(part.path))?.size !== part.length) throw new Error(`${part.path}: unexpected resource pack length`);
    }
    return;
  }
  // Fixed-width placeholders validate names and the final manifest budget without reading payloads.
  plugins.parseManifest(JSON.stringify({
    ...manifest,
    resources: entries.map(({ name, bytes }) => ({ name, bytes, sha256: digestPlaceholder })),
    resourcePacks: { bytes, indexSha256: digestPlaceholder },
  }));
}

export async function prepareResources(directory, manifest, options = {}) {
  const { original, output, signal } = options;
  const { built, entries, length, bytes, inputs } = await resourcePlan(directory, manifest, options);
  const resources = { length, bytes, large: length >= bytes, chunks: () => chunks(inputs()) };
  if (!length) {
    return { parsed: manifest, manifest: original ?? Buffer.from(JSON.stringify(manifest)), resources };
  }
  return withProgress(output ? "Packing resources" : "Hashing resources", length, async advance => {
    const progress = signal ? count => { signal.throwIfAborted(); advance(count); } : advance;
    const layout = await writePacks(entries, inputs, output, length, bytes, progress);
    if (built && manifest.resourcePacks.indexSha256 !== layout.resourcePacks.indexSha256) {
      throw new Error("Resource index digest mismatch.");
    }
    const rendered = built && bytes === manifest.resourcePacks.bytes && original
      ? original : Buffer.from(JSON.stringify({ ...manifest, ...layout }));
    const parsed = plugins.parseManifest(rendered.toString("utf8"));
    return { parsed, manifest: rendered, resources };
  }, resources);
}
