import { constants } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { MAX_JSON_BYTES, parseJsonValue } from "../dist/ekdys-sdk.js";

const decode = new TextDecoder("utf-8", { fatal: true });

export async function info(path) {
  try {
    return await lstat(path);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}

export async function fileInfo(path) {
  const metadata = await info(path);
  if (metadata && !metadata.isFile()) throw new Error(`${path}: expected a regular file`);
  return metadata;
}

// Fill an existing resource slice or allocate the exact size of an individual input.
export async function readBytes(path, limit, buffer) {
  if (!constants.O_NOFOLLOW) await fileInfo(path);
  const file = await open(path, constants.O_RDONLY | (constants.O_NONBLOCK ?? 0) | (constants.O_NOFOLLOW ?? 0));
  try {
    const metadata = await file.stat();
    const { size } = metadata;
    if (!metadata.isFile() || !size || size > limit || (buffer && buffer.length !== size)) {
      throw new Error(`${path}: expected a regular file of 1 to ${limit} bytes`);
    }
    const data = buffer ?? Buffer.allocUnsafe(size);
    let offset = 0;
    while (offset < size) {
      const { bytesRead } = await file.read(data, offset, size - offset);
      if (!bytesRead) throw new Error(`${path}: truncated file`);
      offset += bytesRead;
    }
    if ((await file.stat()).size !== size) throw new Error(`${path}: size changed while reading`);
    return data;
  } finally {
    await file.close();
  }
}

export async function readJson(path) {
  const data = await readBytes(path, MAX_JSON_BYTES);
  try {
    const value = parseJsonValue(decode.decode(data));
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected a JSON object");
    return value;
  } catch (error) {
    throw new Error(`${path}: ${error.message}`, { cause: error });
  }
}

export function jsonBytes(value) {
  return Buffer.from(JSON.stringify(value, null, 2) + "\n");
}
