import { parseJsonValue } from "./json.js";

export const WIDGET_ATTACHMENT_PART_CHARS = 1536;
const PART_BYTES = WIDGET_ATTACHMENT_PART_CHARS / 4 * 3;
export const MAX_WIDGET_ATTACHMENT_BYTES = 512 * 1024;
export const MAX_WIDGET_ATTACHMENT_COUNT = 4;
export const WIDGET_ATTACHMENT_PAGE_PARTS = 8;
export const MAX_WIDGET_ATTACHMENT_PARTS = Math.ceil(MAX_WIDGET_ATTACHMENT_BYTES / PART_BYTES);
export const SMALL_WIDGET_ATTACHMENT_BYTES = PART_BYTES * 4;

/** Work in raw bytes. The last part can be shorter than a full part. */
export function attachmentPartCount(bytes: number): number {
  return Math.ceil(bytes / PART_BYTES);
}

export function isAttachmentPart(value: unknown, bytes: number, part: number): value is string {
  if (!Number.isSafeInteger(bytes) || bytes < 1 || bytes > MAX_WIDGET_ATTACHMENT_BYTES ||
      !Number.isSafeInteger(part) || part < 0 || part >= MAX_WIDGET_ATTACHMENT_PARTS) return false;
  const remaining = bytes - part * PART_BYTES;
  const expected = Math.min(remaining, PART_BYTES);
  if (expected <= 0 || typeof value !== "string" || value.length !== 4 * Math.ceil(expected / 3)) return false;
  const padding = (3 - expected % 3) % 3;
  const pattern = padding === 0 ? /^[A-Za-z0-9+/]+$/u :
    padding === 1 ? /^[A-Za-z0-9+/]*[AEIMQUYcgkosw048]=$/u : /^[A-Za-z0-9+/]*[AQgw]==$/u;
  return pattern.test(value);
}

/** A page begins on a record boundary and covers every remaining part in that record. */
export function attachmentPageParts(value: unknown, bytes: number, part: number): string[] | null {
  if (typeof value !== "string" || part % WIDGET_ATTACHMENT_PAGE_PARTS !== 0) return null;
  const count = Math.min(WIDGET_ATTACHMENT_PAGE_PARTS, attachmentPartCount(bytes) - part);
  if (count < 1 || value.length > count * WIDGET_ATTACHMENT_PART_CHARS) return null;
  const parts: string[] = [];
  for (let index = 0; index < count; index++) {
    const start = index * WIDGET_ATTACHMENT_PART_CHARS;
    const segment = value.slice(start, start + WIDGET_ATTACHMENT_PART_CHARS);
    if (!isAttachmentPart(segment, bytes, part + index)) return null;
    parts.push(segment);
  }
  return parts;
}

/** Decode one staged record for the caller's current transfer generation. */
export function parseAttachmentPage(
  value: string | null, generation: number, bytes: number, part: number, pageParts = 4,
): string[] {
  if (value === null) return [];
  const record = parseJsonValue(value);
  if (record === null || typeof record !== "object" || Array.isArray(record) ||
      Object.keys(record).length !== 2 || typeof record.generation !== "number" ||
      !Number.isSafeInteger(record.generation) || record.generation < 1 || !Array.isArray(record.parts)) {
    throw new Error("invalid_attachment_page");
  }
  if (record.generation !== generation) return [];
  return validateAttachmentPageParts(record.parts, bytes, part, pageParts);
}

/** Validate the already decoded parts of a record owned by the caller's storage schema. */
export function validateAttachmentPageParts(parts: unknown[], bytes: number, part: number, pageParts: number): string[] {
  if (pageParts !== 4 && pageParts !== WIDGET_ATTACHMENT_PAGE_PARTS) throw new Error("invalid_attachment_page");
  const start = part - part % pageParts;
  if (parts.length > pageParts ||
      !parts.every((data, offset) => isAttachmentPart(data, bytes, start + offset))) {
    throw new Error("invalid_attachment_page");
  }
  return parts as string[];
}
