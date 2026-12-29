import { constants } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { MAX_JSON_BYTES, parseJsonValue } from "../src/json.ts";

const decode = new TextDecoder("utf-8", { fatal: true });

export async function info(path, options) {
  try {
    return await lstat(path, options);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}

export async function fileInfo(path) {
  const metadata = await info(path);
  if (metadata && !metadata.isFile()) throw new Error(`${path}: expected a regular file`);
  return metadata;
}

async function openInput(path) {
  if (!constants.O_NOFOLLOW) await fileInfo(path);
  return open(path, constants.O_RDONLY | (constants.O_NONBLOCK ?? 0) | (constants.O_NOFOLLOW ?? 0));
}

export async function* readBlocks(path, length, block) {
  await using file = await openInput(path);
  const metadata = await file.stat({ bigint: true });
  if (!metadata.isFile() || metadata.size !== BigInt(length)) throw new Error(path + ": unexpected file or length");
  for (let remaining = length; remaining > 0; remaining -= block) {
    yield await readExactly(file, path, Buffer.allocUnsafe(Math.min(block, remaining)));
  }
  const after = await file.stat({ bigint: true });
  const current = await lstat(path, { bigint: true });
  if (after.size !== metadata.size || metadata.mtimeNs !== after.mtimeNs ||
      current.dev !== metadata.dev || current.ino !== metadata.ino) {
    throw new Error(path + ": file changed while reading");
  }
}

export async function withRegularFile(path, read) {
  await using file = await openInput(path);
  const metadata = await file.stat();
  if (!metadata.isFile()) throw new Error(`${path}: expected a regular file`);
  return await read(file, metadata);
}

export async function readExactly(file, path, data) {
  let offset = 0;
  while (offset < data.length) {
    const { bytesRead } = await file.read(data, offset, data.length - offset);
    if (!bytesRead) throw new Error(`${path}: truncated file`);
    offset += bytesRead;
  }
  return data;
}

export async function readBytes(path, limit) {
  return withRegularFile(path, async (file, { size }) => {
    if (!size || size > limit) {
      throw new Error(`${path}: expected a regular file of 1 to ${limit} bytes`);
    }
    const data = await readExactly(file, path, Buffer.allocUnsafe(size));
    if ((await file.stat()).size !== size) throw new Error(`${path}: size changed while reading`);
    return data;
  });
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
