import { parseJsonValue } from "./json.js";
import { displayTitle, hexIdentifier, safeInteger } from "./validation.js";

export const WIDGET_ATTACHMENT_PART_CHARS = 1536;
const PART_BYTES = WIDGET_ATTACHMENT_PART_CHARS / 4 * 3;
export const MAX_WIDGET_ATTACHMENT_COUNT = 4;
export const WIDGET_ATTACHMENT_PAGE_PARTS = 8;
export const SMALL_WIDGET_ATTACHMENT_BYTES = PART_BYTES * 4;

export type WidgetAttachmentItem = { attachmentBytes: number; attachmentSha256: string; attachmentName?: string };

export function validAttachmentItem(bytes: unknown, sha256: unknown, name: unknown): boolean {
  return safeInteger(bytes) && hexIdentifier(sha256, 32) && (name === undefined ||
    displayTitle(name, 64) && !name.startsWith(".") && name === name.trim() && !/[\\/:*?"<>|\p{Cf}]/u.test(name));
}

/** Only the display metadata belongs in the view. Storage slots stay in plugin state. */
export function attachmentItem({ bytes, sha256, name }: { bytes: number; sha256: string; name?: string }): WidgetAttachmentItem {
  if (!validAttachmentItem(bytes, sha256, name)) throw new Error("invalid_attachment_item");
  const item: WidgetAttachmentItem = { attachmentBytes: bytes, attachmentSha256: sha256 };
  if (name !== undefined) item.attachmentName = name;
  return item;
}

/** Work in raw bytes. The last part can be shorter than a full part. */
export function attachmentPartCount(bytes: number): number {
  return Math.ceil(bytes / PART_BYTES);
}

export type AttachmentPosition = { bytes: number; part: number };
export type AttachmentPageOptions = AttachmentPosition & { pageParts?: 4 | typeof WIDGET_ATTACHMENT_PAGE_PARTS };

function validPage(bytes: number, part: number, pageParts: number): boolean {
  return (pageParts === WIDGET_ATTACHMENT_PAGE_PARTS || pageParts === 4) && validPosition(bytes, part);
}

function validPosition(bytes: number, part: number): boolean {
  return Number.isSafeInteger(bytes) && bytes > 0 && Number.isSafeInteger(part) &&
    part >= 0 && part < attachmentPartCount(bytes);
}

export function isAttachmentPart(value: unknown, { bytes, part }: AttachmentPosition): value is string {
  if (!validPosition(bytes, part)) return false;
  const remaining = bytes - part * PART_BYTES;
  const expected = Math.min(remaining, PART_BYTES);
  if (expected <= 0 || typeof value !== "string" || value.length !== 4 * Math.ceil(expected / 3)) return false;
  const padding = (3 - expected % 3) % 3;
  const pattern = padding === 0 ? /^[A-Za-z0-9+/]+$/u :
    padding === 1 ? /^[A-Za-z0-9+/]*[AEIMQUYcgkosw048]=$/u : /^[A-Za-z0-9+/]*[AQgw]==$/u;
  return pattern.test(value);
}

/** A page begins on a record boundary and covers every remaining part in that record. */
export function attachmentPageParts(
  value: unknown, { bytes, part, pageParts = WIDGET_ATTACHMENT_PAGE_PARTS }: AttachmentPageOptions,
): string[] | null {
  if (typeof value !== "string" || !validPage(bytes, part, pageParts) || part % pageParts !== 0) return null;
  const count = Math.min(pageParts, attachmentPartCount(bytes) - part);
  if (value.length > count * WIDGET_ATTACHMENT_PART_CHARS) return null;
  const parts: string[] = [];
  for (let index = 0; index < count; index++) {
    const start = index * WIDGET_ATTACHMENT_PART_CHARS;
    const segment = value.slice(start, start + WIDGET_ATTACHMENT_PART_CHARS);
    if (!isAttachmentPart(segment, { bytes, part: part + index })) return null;
    parts.push(segment);
  }
  return parts;
}

/** Decode one staged record for the caller's current transfer generation. */
export function parseAttachmentPage(
  value: string | null, { generation, ...position }: AttachmentPageOptions & { generation: number },
): string[] {
  if (value === null) return [];
  const record = parseJsonValue(value);
  if (record === null || typeof record !== "object" || Array.isArray(record) ||
      Object.keys(record).length !== 2 || typeof record.generation !== "number" ||
      !Number.isSafeInteger(record.generation) || record.generation < 1 || !Array.isArray(record.parts)) {
    throw new Error("invalid_attachment_page");
  }
  if (record.generation !== generation) return [];
  return validateAttachmentPageParts(record.parts, position);
}

/** Validate the already decoded parts of a record owned by the caller's storage schema. */
export function validateAttachmentPageParts(
  parts: unknown[], { bytes, part, pageParts = WIDGET_ATTACHMENT_PAGE_PARTS }: AttachmentPageOptions,
): string[] {
  if (!validPage(bytes, part, pageParts) || !Array.isArray(parts) || parts.length > pageParts) {
    throw new Error("invalid_attachment_page");
  }
  const start = part - part % pageParts;
  for (let i = 0; i < parts.length; i++) {
    if (!isAttachmentPart(parts[i], { bytes, part: start + i })) throw new Error("invalid_attachment_page");
  }
  return parts as string[];
}
