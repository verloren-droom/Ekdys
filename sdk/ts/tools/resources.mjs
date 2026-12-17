import { createHash } from "node:crypto";
import { opendir } from "node:fs/promises";
import { join } from "node:path";
import { MAX_PLUGIN_RESOURCES, MAX_RESOURCE_BYTES, MAX_RESOURCES_BYTES, parseManifest } from "../dist/ekdys-sdk.js";
import { info, readBytes } from "./files.mjs";

function digest(data) {
  return createHash("sha256").update(data).digest("hex");
}

export async function prepareResources(directory, manifest, { shared, original, selected } = {}) {
  const files = new Map();
  let size = 0;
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
      const bytes = (await info(path))?.size;
      if (!bytes || bytes > MAX_RESOURCE_BYTES || size + bytes > MAX_RESOURCES_BYTES || files.size >= MAX_PLUGIN_RESOURCES) {
        throw new Error(`${path}: exceeds plugin resource limits or is empty`);
      }
      files.set(name, { path, bytes });
      size += bytes;
    }
  }
  // Fill one buffer in the manifest's byte order. The digest covers the same
  // bytes used by both the local package and the preview protocol.
  if (!size && original) return { parsed: manifest, manifest: original, resources: Buffer.alloc(0) };
  const resources = Buffer.allocUnsafe(size);
  const table = [];
  let offset = 0;
  for (const name of [...files.keys()].sort()) {
    const { path, bytes } = files.get(name);
    const data = await readBytes(path, bytes, resources.subarray(offset, offset + bytes));
    table.push({ name, bytes, sha256: digest(data) });
    offset += bytes;
  }
  const rendered = Buffer.from(JSON.stringify(table.length ? { ...manifest, resources: table } : manifest));
  const parsed = parseManifest(rendered.toString("utf8"));
  return { parsed, manifest: rendered, resources };
}

export async function verifiedResources(directory, manifest) {
  if (await info(join(directory, "resources"))) throw new Error("Choose either built or source resources.");
  if (!manifest.resources.length) return Buffer.alloc(0);
  const data = await readBytes(join(directory, "resources.bin"), MAX_RESOURCES_BYTES);
  let offset = 0;
  for (const resource of manifest.resources) {
    const end = offset + resource.bytes;
    if (end > data.length || digest(data.subarray(offset, end)) !== resource.sha256) {
      throw new Error(`Resource digest mismatch: ${resource.name}`);
    }
    offset = end;
  }
  if (offset !== data.length) throw new Error("Unexpected trailing resource data.");
  return data;
}
