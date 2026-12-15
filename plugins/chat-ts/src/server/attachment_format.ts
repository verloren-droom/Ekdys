import { parseJsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { attachmentFormat, type AttachmentFile, type AttachmentFormat } from "../shared/attachments.js";
import { invalid } from "./records.js";

const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

export function decodeParts(parts: readonly string[], size: number): Uint8Array {
  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const part of parts) {
    let buffer = 0;
    let bits = 0;
    for (const symbol of part) {
      if (symbol === "=") break;
      buffer = (buffer << 6) | alphabet.indexOf(symbol);
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        bytes[offset++] = (buffer >> bits) & 255;
      }
    }
  }
  return bytes;
}

export function checkMediaHeader(part: string, format: "m4a" | "mp4", size: number) {
  const bytes = decodeParts([part], part.length / 4 * 3);
  const fourcc = (offset: number) => String.fromCharCode(...bytes.subarray(offset, offset + 4));
  const end = new DataView(bytes.buffer).getUint32(0);
  if (fourcc(4) !== "ftyp" || end < 16 || end > size || end > bytes.length || end % 4 !== 0) invalid();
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
  const tail = previous ? decodeParts([previous.slice(-4)], 3) : undefined;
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
  if (tail) {
    let start = tail.length - 1;
    while (start >= 0 && (tail[start]! & 0xc0) === 0x80) start--;
    if (start >= 0 && tail[start]! >= 0xc0) {
      for (let i = start; i < tail.length; i++) consume(tail[i]!);
    }
  }
  for (const part of parts) {
    const padding = part.endsWith("==") ? 2 : part.endsWith("=") ? 1 : 0;
    const bytes = decodeParts([part], part.length / 4 * 3 - padding);
    for (const byte of bytes) consume(byte);
  }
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
    checkMediaHeader(attachment.parts[0]!, format, attachment.bytes);
    return;
  }
  if (format === "pdf") {
    const header = String.fromCharCode(...decodeParts(attachment.parts.slice(0, 1), 9));
    if (!/^%PDF-(?:1[.][0-7]|2[.]0)[\r\n]$/u.test(header)) invalid();
    return;
  }
  checkText(attachment.parts, undefined, true, format === "json");
}
