import { parseJsonValue, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { attachmentPartCount, isAttachmentPart, isAttachmentSha256, isAttachmentName, SMALL_ATTACHMENT_BYTES, MAX_ATTACHMENT_COUNT, type AttachmentFile } from "../shared/attachments.js";
import { exact, identifier, invalid, object, positiveSequence, type Fields } from "./records.js";

type RecordInput = NonNullable<DataInput["record"]>;
export type StoredFile = AttachmentFile & { parts: string[] };
export type StoredAttachment = StoredFile & { sender: string; token: string; startedAt: number; batch?: { count: number; files: StoredFile[] } };

const STAGING_MILLISECONDS = 30_000;

export function attachmentKey(conversation: string, slot: number) {
  // A fixed-width pair of 128-bit IDs fits the record key after radix conversion.
  return conversation.startsWith("group:")
    ? `attachment:${conversation}:${slot}`
    : `attachment:${BigInt("0x" + conversation).toString(36)}:${slot}`;
}

function storedFile(raw: Fields): StoredFile {
  const { bytes, parts, sha256, name } = raw;
  if (!exact(raw, "bytes", "parts", "sha256", ...(name === undefined ? [] : ["name"])) ||
      !isAttachmentSha256(sha256) || !positiveSequence(bytes, SMALL_ATTACHMENT_BYTES) ||
      (name !== undefined && !isAttachmentName(name)) || !Array.isArray(parts) || parts.length < 1 ||
      parts.length > attachmentPartCount(bytes) || !parts.every((part, index) => isAttachmentPart(part, bytes, index))) invalid();
  return { bytes, parts: parts as string[], sha256, ...(name === undefined ? {} : { name }) };
}

export function storedAttachment(record: RecordInput): StoredAttachment | null {
  if (record.value === null) return null;
  const raw = object(parseJsonValue(record.value));
  if (exact(raw, "cancelled") && raw.cancelled === true) return null;
  const { sender, token, startedAt, batch, ...file } = raw;
  if (!identifier(sender) || !identifier(token) || !positiveSequence(startedAt)) invalid();
  const first = { sender, token, startedAt, ...storedFile(file) };
  if (batch === undefined) return first;
  const { count, files } = object(batch);
  if (!exact(object(batch), "count", "files") || !positiveSequence(count, MAX_ATTACHMENT_COUNT) ||
      count < 2 || !Array.isArray(files) || files.length >= count) invalid();
  const more = files.map(file => storedFile(object(file)));
  if ([first, ...more].slice(0, -1).some(file => file.parts.length !== attachmentPartCount(file.bytes))) invalid();
  return { ...first, batch: { count, files: more } };
}

export function expired(stored: StoredAttachment): boolean {
  const now = Date.now();
  return now < stored.startedAt || now - stored.startedAt >= STAGING_MILLISECONDS;
}

export function smallAttachmentActive(record: RecordInput): boolean {
  const stored = storedAttachment(record);
  return stored !== null && !expired(stored);
}
