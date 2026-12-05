import { displayTitle, MAX_WIDGET_ATTACHMENT_BYTES, MAX_WIDGET_ATTACHMENT_COUNT, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { MAX_MESSAGES } from "./limits.js";

export {
  MAX_WIDGET_ATTACHMENT_COUNT as MAX_ATTACHMENT_COUNT,
  MAX_WIDGET_ATTACHMENT_BYTES as MAX_ATTACHMENT_BYTES,
  MAX_WIDGET_ATTACHMENT_PARTS as MAX_ATTACHMENT_PARTS,
  SMALL_WIDGET_ATTACHMENT_BYTES as SMALL_ATTACHMENT_BYTES,
  attachmentPartCount, isAttachmentPart,
} from "../../../../sdk/ts/dist/ekdys-sdk.js";
export const ATTACHMENT_MESSAGE = "Attachment";
export const attachmentFormats = ["png", "txt", "csv", "json", "m4a", "mp4", "pdf", "jpeg"] as const;
export type AttachmentFormat = typeof attachmentFormats[number];
export const defaultAttachmentFormats = attachmentFormats.filter(format => format !== "pdf");

export function attachmentFormatMask(formats: readonly AttachmentFormat[]): number {
  return formats.reduce((mask, format) => mask | (1 << attachmentFormats.indexOf(format)), 0);
}

export function formatsFromMask(mask: unknown): AttachmentFormat[] | null {
  if (typeof mask !== "number" || !Number.isInteger(mask) || mask < 0 ||
      mask >= 1 << attachmentFormats.length) return null;
  return attachmentFormats.filter((_, index) => (mask & (1 << index)) !== 0);
}

export type AttachmentFile = { bytes: number; sha256: string; name?: string };
export type AttachmentReference = AttachmentFile & { slot: number; batchSlot?: number; paged?: true | 8 };

export function isAttachmentSha256(value: unknown): value is string {
  return typeof value === "string" && /^[a-f0-9]{64}$/u.test(value);
}

export function isAttachmentFormat(value: unknown): value is AttachmentFormat {
  return attachmentFormats.some(format => value === format);
}

export function isAttachmentName(value: unknown): value is string {
  if (!displayTitle(value, 64) || typeof value !== "string" || value !== value.trim() ||
      value.startsWith(".") || /[\\/:*?"<>|\p{Cf}]/u.test(value)) return false;
  return value.includes(".") && isAttachmentFormat(canonicalExtension(value));
}

export function attachmentFormat(name: string | undefined): AttachmentFormat {
  return name === undefined ? "png" : canonicalExtension(name) as AttachmentFormat;
}

function canonicalExtension(name: string): string {
  const extension = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
  return extension === "jpg" ? "jpeg" : extension;
}

export function parseAttachmentFile(input: JsonValue | undefined): AttachmentFile | null {
  if (input === undefined || input === null || typeof input !== "object" || Array.isArray(input)) return null;
  const { bytes, sha256, name } = input;
  if (Object.keys(input).length !== (name === undefined ? 2 : 3) ||
      typeof bytes !== "number" || !Number.isInteger(bytes) || bytes < 1 || bytes > MAX_WIDGET_ATTACHMENT_BYTES ||
      !isAttachmentSha256(sha256) || (name !== undefined && !isAttachmentName(name))) return null;
  return { bytes, sha256, ...(name === undefined ? {} : { name }) };
}

export function parseAttachmentReference(input: JsonValue | undefined): AttachmentReference | null {
  if (input === undefined || input === null || typeof input !== "object" || Array.isArray(input)) return null;
  const { slot, batchSlot, paged, ...raw } = input;
  const file = parseAttachmentFile(raw);
  if (!file || (paged !== undefined && paged !== true && paged !== 8) ||
      typeof slot !== "number" || !Number.isSafeInteger(slot) || slot < 1 || slot > MAX_MESSAGES ||
      (batchSlot !== undefined && (typeof batchSlot !== "number" || !Number.isSafeInteger(batchSlot) ||
        batchSlot < 1 || batchSlot >= slot || slot - batchSlot >= MAX_WIDGET_ATTACHMENT_COUNT))) return null;
  return { ...file, slot, ...(batchSlot === undefined ? {} : { batchSlot }), ...(paged ? { paged } : {}) };
}
