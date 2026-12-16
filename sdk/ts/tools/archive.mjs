import { createHash } from "node:crypto";
import { createWriteStream } from "node:fs";
import { pipeline } from "node:stream/promises";
import { createGzip } from "node:zlib";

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
  data.write(bytes.toString(8).padStart(11, "0"), 124);
  data.write("00000000000", 136);
  data.fill(0x20, 148, 156);
  data.write("0", 156);
  data.write("ustar", 257);
  data.write("00", 263);
  const checksum = data.reduce((sum, byte) => sum + byte, 0);
  data.write(checksum.toString(8).padStart(6, "0") + "\0 ", 148);
  return data;
}

export async function writeArchive(path, files, executable) {
  const chunks = [];
  let expanded = end.length;
  for (const [name, data] of Object.entries(files)) {
    const padding = (block - data.length % block) % block;
    chunks.push(header(name, data.length, name === executable), data);
    if (padding) chunks.push(end.subarray(0, padding));
    expanded += block + data.length + padding;
  }
  chunks.push(end);

  async function compress(level) {
    const hash = createHash("sha256");
    const output = createWriteStream(path, { flags: level === 0 ? "w" : "wx" });
    await pipeline(chunks, createGzip({ level }), async function* (stream) {
      for await (const chunk of stream) {
        hash.update(chunk);
        yield chunk;
      }
    }, output);
    return { bytes: output.bytesWritten, digest: hash.digest("hex") };
  }

  const archive = await compress(6);
  // The host accepts at most 128 expanded bytes per compressed byte.
  return expanded <= archive.bytes * 128 ? archive.digest : (await compress(0)).digest;
}
