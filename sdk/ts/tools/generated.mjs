import { withCleanup } from "./errors.mjs";
import { randomUUID } from "node:crypto";
import { link, open, rename, unlink } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import { fileInfo, readExactly, withRegularFile } from "./files.mjs";

const header = Buffer.from("// Generated from i18n sources. Do not edit.\n");
const equal = Symbol("unchanged");

async function current(path, expected) {
  try {
    return await withRegularFile(path, async (file, { dev, ino, size, ctimeMs }) => {
      // A foreign or stale file can be much larger than our output.
      const length = size === expected?.length ? size : Math.min(header.length, size);
      const data = await readExactly(file, path, Buffer.allocUnsafe(length));
      if (expected && data.equals(expected)) return equal;
      if (!data.subarray(0, header.length).equals(header)) {
        throw new Error(`${path}: refusing to overwrite a handwritten file`);
      }
      return `${dev}:${ino}:${size}:${ctimeMs}`;
    });
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}

/** Publish a complete file and preserve timestamps on no-op builds.
 * A missing body retires an obsolete generated file, never a user's source. */
export async function writeGenerated(path, body, { check = false, verify } = {}) {
  const contents = body === undefined ? undefined : Buffer.concat([header, Buffer.from(body)]);
  const previous = await current(path, contents);
  if (previous === equal || (!contents && !previous)) return;
  if (check) throw new Error(`${path}: generated translations are out of date`);
  if (verify && !await verify()) throw new Error(`${path}: translations changed during generation`);
  if (!contents) {
    const latest = await current(path);
    if (!latest) return;
    if (latest !== previous) {
      // An open handle can see a changed ctime after another build unlinks
      // the same file. Only a still-present replacement is a conflict.
      if (!await fileInfo(path)) return;
      throw new Error(`${path}: translations changed during generation`);
    }
    return removeIfPresent(path);
  }
  const temporary = join(dirname(path), `.${basename(path)}-${randomUUID()}.tmp`);
  const file = await open(temporary, "wx");
  return withCleanup(async () => {
    await withCleanup(() => file.writeFile(contents), () => file.close());
    if (previous === undefined) {
      try {
        // Atomic creation must not replace a file created during compilation.
        return await link(temporary, path);
      } catch (error) {
        if (error.code !== "EEXIST") throw error;
      }
    }
    const latest = await current(path, contents);
    if (latest === equal) return;
    if (latest !== previous) throw new Error(`${path}: translations changed during generation`);
    await rename(temporary, path);
  }, () => removeIfPresent(temporary));
}

async function removeIfPresent(path) {
  try {
    await unlink(path);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}
