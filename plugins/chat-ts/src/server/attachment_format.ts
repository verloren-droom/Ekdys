import { parseJsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { attachmentFormat, type AttachmentFile, type AttachmentFormat } from "../shared/attachments.js";
import { invalid } from "./records.js";

const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// The SDK has already verified the alphabet, padding and exact part length.
function decode(part: string, consume: (byte: number) => void) {
  let buffer = 0;
  let bits = 0;
  for (let i = 0; i < part.length; i++) {
    const symbol = part[i]!;
    if (symbol === "=") break;
    buffer = (buffer << 6) | alphabet.indexOf(symbol);
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      consume((buffer >> bits) & 255);
    }
  }
}

function headerBytes(part: string) {
  const bytes = new Uint8Array(part.length / 4 * 3);
  let length = 0;
  decode(part, byte => { bytes[length++] = byte; });
  return bytes.subarray(0, length);
}

function checkMediaHeader(part: string, format: "m4a" | "mp4") {
  const end = new DataView(headerBytes(part.slice(0, 8)).buffer).getUint32(0);
  if (end < 16 || end % 4 !== 0) invalid();
  const bytes = headerBytes(part.slice(0, Math.ceil(end / 3) * 4));
  const fourcc = (offset: number) => String.fromCharCode(...bytes.subarray(offset, offset + 4));
  if (end > bytes.length || fourcc(4) !== "ftyp") invalid();
  const brands = format === "mp4" ? ["isom", "iso2", "mp41", "mp42", "avc1"] : ["M4A ", "isom", "mp42"];
  if (brands.includes(fourcc(8))) return;
  for (let offset = 16; offset < end; offset += 4) {
    if (brands.includes(fourcc(offset))) return;
  }
  invalid();
}

export function checkImageHeader(format: AttachmentFormat, part: string | undefined) {
  if ((format === "png" && !part?.startsWith("iVBORw0KGgo")) ||
      (format === "jpeg" && !part?.startsWith("/9j/"))) invalid();
}

// A complete Base64 quartet carries the three possible trailing bytes
// of an unfinished UTF-8 scalar. No decoder state needs to be persisted.
export function checkText(parts: string[], previous: string | undefined, final: boolean, json = false) {
  let width = 0;
  let code = 0;
  let minimum = 0;
  const units: number[] = [];
  function consume(byte: number) {
    if (width === 0) {
      if (byte < 0x80) {
        if ((byte < 32 && byte !== 9 && byte !== 10 && byte !== 13) || byte === 127) invalid();
        if (json) units.push(byte);
        return;
      }
      if (byte < 0xc2 || byte > 0xf4) invalid();
      width = byte < 0xe0 ? 1 : byte < 0xf0 ? 2 : 3;
      minimum = width === 1 ? 0x80 : width === 2 ? 0x800 : 0x10000;
      code = byte & (0x3f >> width);
      return;
    }
    if ((byte & 0xc0) !== 0x80) invalid();
    code = (code << 6) | (byte & 63);
    if (--width !== 0) return;
    if (code < minimum || code < 0xa0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) invalid();
    if (json) units.push(code);
  }
  if (previous) {
    const tail = headerBytes(previous.slice(-4));
    let start = tail.length - 1;
    while (start >= 0 && (tail[start]! & 0xc0) === 0x80) start--;
    if (start >= 0 && tail[start]! >= 0xc0) {
      for (let i = start; i < tail.length; i++) consume(tail[i]!);
    }
  }
  for (const part of parts) decode(part, consume);
  if (final && width !== 0) invalid();
  if (json) parseJsonValue(String.fromCodePoint(...units));
}

export function checkFile(attachment: AttachmentFile & { parts: string[] }) {
  const format = attachmentFormat(attachment.name);
  if (format === "png" || format === "jpeg") {
    checkImageHeader(format, attachment.parts[0]);
    return;
  }
  if (format === "mp4" || format === "m4a") {
    checkMediaHeader(attachment.parts[0]!, format);
    return;
  }
  if (format === "pdf") {
    const header = String.fromCharCode(...headerBytes(attachment.parts[0]!.slice(0, 12)));
    if (!/^%PDF-(?:1[.][0-7]|2[.]0)[\r\n]$/u.test(header)) invalid();
    return;
  }
  checkText(attachment.parts, undefined, true, format === "json");
}
