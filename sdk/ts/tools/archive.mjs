import { createHash } from "node:crypto";
import { open } from "node:fs/promises";
import { pipeline } from "node:stream/promises";
import { constants, createGzip } from "node:zlib";
import { RESOURCE_BLOCK_BYTES } from "../dist/ekdys-sdk.js";
import { withCleanup } from "./errors.mjs";
import { readBlocks } from "./files.mjs";
import { withProgress } from "./progress.mjs";

const block = 512;
const end = Buffer.alloc(2 * block);

export function packageSha256(manifest, source) {
  const hash = createHash("sha256").update("Ekdys M1 plugin package\0\x01");
  const length = Buffer.allocUnsafe(8);
  for (const data of [manifest, source]) {
    length.writeBigUInt64BE(BigInt(data.length));
    hash.update(length).update(data);
  }
  return hash.digest("hex");
}

// Only the fixed regular files of a package are written. Zero timestamps,
// owners and padding make the result independent of the source filesystem.
function header(name, bytes, executable) {
  const data = Buffer.alloc(block);
  data.write(name);
  data.write(executable ? "0000755" : "0000644", 100);
  data.write("0000000", 108);
  data.write("0000000", 116);
  if (bytes < 8 * 1024 ** 3) data.write(bytes.toString(8).padStart(11, "0"), 124);
  else {
    data[124] = 0x80;
    data.writeBigUInt64BE(BigInt(bytes), 128);
  }
  data.write("00000000000", 136);
  data.fill(0x20, 148, 156);
  data.write("0", 156);
  data.write("ustar", 257);
  data.write("00", 263);
  const checksum = data.reduce((sum, byte) => sum + byte, 0);
  data.write(checksum.toString(8).padStart(6, "0") + "\0 ", 148);
  return data;
}

export async function writeArchive(path, files, executable, resources) {
  const total = Object.values(files).reduce((sum, data) => sum + data.length, resources?.length ?? 0);
  let expanded;
  async function* chunks(advance) {
    expanded = end.length;
    function* entries() {
      yield* Object.entries(files);
      for (const part of resources?.parts() ?? []) yield [part.name, part];
    }
    for (const [name, data] of entries()) {
      const padding = (block - data.length % block) % block;
      yield header(name, data.length, name === executable);
      if (Buffer.isBuffer(data)) {
        yield data;
        advance(data.length);
      } else {
        for await (const chunk of readBlocks(data.path, data.length, RESOURCE_BLOCK_BYTES)) {
          yield chunk;
          advance(chunk.length);
        }
      }
      if (padding) yield end.subarray(0, padding);
      expanded += block + data.length + padding;
    }
    yield end;
  }

  async function compress(strategy, advance) {
    const hash = createHash("sha256");
    let written = 0;
    await pipeline(chunks(advance), createGzip({ strategy }), async stream => {
      // RFC 1952 byte 9 records the build host. Mark it unknown before hashing
      // so the same archive has the same digest on every supported system.
      let osByte = 9;
      for await (const chunk of stream) {
        if (osByte >= 0 && osByte < chunk.length) chunk[osByte] = 255;
        osByte -= chunk.length;
        hash.update(chunk);
        let offset = 0;
        while (offset < chunk.length) {
          const { bytesWritten } = await file.write(chunk, offset, chunk.length - offset, written);
          if (!bytesWritten) throw new Error("Could not write plugin archive.");
          offset += bytesWritten;
          written += bytesWritten;
        }
      }
    });
    if (strategy === constants.Z_DEFAULT_STRATEGY && expanded > written * 128) {
      // Reuse the exclusive handle when repetitive data needs literal coding.
      await file.truncate(0);
      return;
    }
    await closeArchive();
    return hash.digest("hex");
  }

  let file = await open(path, "wx", 0o600);
  async function closeArchive() {
    const current = file;
    file = undefined;
    await current?.close();
  }
  return withCleanup(async () => {
    const digest = await withProgress("Compressing archive", total,
      advance => compress(constants.Z_DEFAULT_STRATEGY, advance), resources);
    return digest ?? withProgress("Recompressing archive", total,
      advance => compress(constants.Z_HUFFMAN_ONLY, advance), resources);
  }, closeArchive);
}
