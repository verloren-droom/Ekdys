import { attachments, parseJsonValue, type DataInput } from "@ekdys/plugin-sdk";
import { MAX_ATTACHMENT_COUNT, parseSmallAttachmentFile, type AttachmentFile } from "../shared/attachments.js";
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

function storedFile({ parts, ...metadata }: Fields): StoredFile {
  const file = parseSmallAttachmentFile(metadata);
  if (!file || !Array.isArray(parts) || parts.length === 0) invalid();
  return { ...file, parts: attachments.validatePage(parts, { bytes: file.bytes, part: 0 }) };
}

export function storedAttachment(record: RecordInput): StoredAttachment | null {
  if (record.value === null) return null;
  const raw = object(parseJsonValue(record.value));
  if (exact(raw, "cancelled") && raw.cancelled === true) return null;
  const { sender, token, startedAt, batch, ...file } = raw;
  if (!identifier(sender) || !identifier(token) || !positiveSequence(startedAt)) invalid();
  const first = { sender, token, startedAt, ...storedFile(file) };
  if (batch === undefined) return first;
  const group = object(batch);
  const { count, files } = group;
  if (!exact(group, "count", "files") || !positiveSequence(count, MAX_ATTACHMENT_COUNT) ||
      count < 2 || !Array.isArray(files) || files.length >= count) invalid();
  const more: StoredFile[] = [];
  for (const entry of files) {
    const previous = more.at(-1) ?? first;
    if (previous.parts.length !== attachments.partCount(previous.bytes)) invalid();
    more.push(storedFile(object(entry)));
  }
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
