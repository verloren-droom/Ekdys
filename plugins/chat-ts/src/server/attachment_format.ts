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
  const bytes = decodeParts(attachment.parts, attachment.bytes);
  let escaped = "";
  for (const byte of bytes) escaped += "%" + byte.toString(16).padStart(2, "0");
  const text = decodeURIComponent(escaped);
  if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(text)) invalid();
  if (format === "json") parseJsonValue(text);
}
