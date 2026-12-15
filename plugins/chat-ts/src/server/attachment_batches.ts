import { attachmentPageParts, parseJsonValue, validateAttachmentPageParts, WIDGET_ATTACHMENT_PAGE_PARTS, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import {
  attachmentFormat, attachmentPartCount, isAttachmentPart, parseAttachmentFile,
  MAX_ATTACHMENT_COUNT, type AttachmentFile, type AttachmentReference,
} from "../shared/attachments.js";
import { MAX_MESSAGES } from "../shared/limits.js";
import { attachmentKey, smallAttachmentActive } from "./attachment_records.js";
import { attachmentRejection, itemToken, nextAttachmentSlot, publishAttachments } from "./attachment_message.js";
import { checkFile, checkText } from "./attachment_format.js";
import { attachmentPolicy, MODERATION } from "./moderation.js";
import type { Message } from "./message.js";
import { cursor, exact, identifier, invalid, object, positiveSequence, reply, select, type Fields } from "./records.js";

type RecordInput = NonNullable<DataInput["record"]>;
type Layout = { pageParts?: 8 };
type Batch = Layout & { progress?: number; sender: string; token: string; generation: number; startedAt: number; files: AttachmentFile[] };
type Scoped = { slot: number; token: string };
type Prepare = Scoped & Layout & { operation: "attachment_prepare"; files: AttachmentFile[] };
type WritePart = Scoped & { operation: "attachment_write_part"; index: number; part: number; previous?: number; page?: true; data: string };
type Publish = Scoped & Layout & { operation: "attachment_publish"; index: number; part: number };
type Abort = Scoped & { operation: "attachment_abort" };
type Renew = Scoped & Layout & { operation: "attachment_renew"; index: number; part: number };
type BatchCommand = Prepare | WritePart | Publish | Abort | Renew;

const BATCH_LIFETIME_MS = 120_000;

function filesFrom(value: unknown): AttachmentFile[] {
  if (!Array.isArray(value) || value.length < 1 || value.length > MAX_ATTACHMENT_COUNT) invalid();
  return value.map(value => parseAttachmentFile(value) ?? invalid());
}

export function batchCommand(fields: Fields, selector: "peer" | "group"): BatchCommand | undefined {
  const { operation, slot, token, index, part, data, previous, page } = fields;
  if (operation !== "attachment_prepare" && operation !== "attachment_write_part" &&
      operation !== "attachment_publish" && operation !== "attachment_abort" && operation !== "attachment_renew") return undefined;
  if (!positiveSequence(slot, MAX_MESSAGES) || !identifier(token)) invalid();
  const keys = ["operation", selector, "slot", "token"];
  if (fields.pageParts !== undefined && fields.pageParts !== 8) invalid();
  const layout = fields.pageParts === 8 ? { pageParts: 8 as const } : {};
  const layoutKeys = Object.keys(layout);
  if (operation === "attachment_prepare" && exact(fields, ...keys, "files", ...layoutKeys)) {
    return { operation, slot, token, ...layout, files: filesFrom(fields.files) };
  }
  if (operation === "attachment_abort" && exact(fields, ...keys)) return { operation, slot, token };
  if (cursor(index, MAX_ATTACHMENT_COUNT - 1) && cursor(part, attachmentPartCount(Number.MAX_SAFE_INTEGER) - 1)) {
    if ((operation === "attachment_publish" || operation === "attachment_renew") && exact(fields, ...keys, "index", "part", ...layoutKeys)) {
      return { operation, slot, token, index, part, ...layout };
    }
    if (operation === "attachment_write_part" && typeof data === "string" &&
        (page === undefined || page === true) && exact(fields, ...keys, "index", "part", "data", ...(page ? ["page"] : []), ...(previous === undefined ? [] : ["previous"])) &&
        (part === 0 && index > 0 ? cursor(previous, attachmentPartCount(Number.MAX_SAFE_INTEGER) - 1) : previous === undefined)) {
      return { operation, slot, token, index, part, data, ...(page ? { page } : {}), ...(previous === undefined ? {} : { previous: Number(previous) }) };
    }
  }
  return invalid();
}

export function batchRecord(conversation: string, slot: number): string {
  return attachmentKey(conversation, slot).replace(/^attachment:/u, "batch:");
}

function partRecord(conversation: string, slot: number, index: number, part: number, pageParts: number): string {
  const page = Math.floor(part / pageParts);
  const key = `${batchRecord(conversation, slot)}:${index}:${page}`;
  if (key.length <= 64) return key;
  // Private pairs take up to 50 digits. Pack slot and file index into two.
  const pair = BigInt("0x" + conversation).toString(36);
  const item = (slot - 1) * MAX_ATTACHMENT_COUNT + index;
  return `p:${pair}:${item.toString(36)}:${page.toString(36)}`;
}

function previousRecord(command: WritePart, conversation: string): string | undefined {
  const { slot, index, part, previous } = command;
  const pageParts = command.page ? 8 : 4;
  if (previous !== undefined) return partRecord(conversation, slot, index - 1, previous, pageParts);
  if (part > 0 && part % pageParts === 0) return partRecord(conversation, slot, index, part - 1, pageParts);
}

export function parseBatch(value: string): Batch | { generation: number; sender?: never } {
  const raw = object(parseJsonValue(value));
  const { sender, token, generation, startedAt, progress } = raw;
  if (!positiveSequence(generation)) invalid();
  if (exact(raw, "generation")) return { generation };
  const layout = raw.pageParts === 8 ? { pageParts: 8 as const } : {};
  if (!exact(raw, "sender", "token", "generation", "startedAt", "files", ...Object.keys(layout), ...(progress === undefined ? [] : ["progress"])) ||
      (progress !== undefined && !positiveSequence(progress)) || !identifier(sender) || !identifier(token) || !cursor(startedAt)) invalid();
  return { sender, token, generation, startedAt, ...(progress === undefined ? {} : { progress }), ...layout, files: filesFrom(raw.files) };
}

function getBatch(record: RecordInput | undefined): Batch | undefined {
  const state = record?.value == null ? undefined : parseBatch(record.value);
  return state?.sender === undefined ? undefined : state;
}

function active(batch: Batch): boolean {
  const now = Date.now();
  return batch.startedAt > 0 && now >= batch.startedAt && now - batch.startedAt < BATCH_LIFETIME_MS;
}

export function batchIsActive(record: RecordInput | undefined): boolean {
  const batch = getBatch(record);
  return batch !== undefined && active(batch);
}

export function selectBatch(command: BatchCommand, conversation: string) {
  const { slot } = command;
  const batch = batchRecord(conversation, slot);
  switch (command.operation) {
    case "attachment_prepare": return select(batch, conversation, MODERATION, attachmentKey(conversation, slot));
    case "attachment_abort": return select(batch, conversation);
    case "attachment_write_part":
      return select(partRecord(conversation, slot, command.index, command.part, command.page ? 8 : 4), conversation, batch, MODERATION, previousRecord(command, conversation));
    case "attachment_renew":
      return select(batch, conversation, MODERATION, partRecord(conversation, slot, command.index, command.part, command.pageParts ?? 4));
    case "attachment_publish":
      return select(conversation, MODERATION, batch, partRecord(conversation, slot, command.index, command.part, command.pageParts ?? 4));
  }
}

export function parseBatchPage(value: string) {
  const page = object(parseJsonValue(value));
  const { generation, owner, parts } = page;
  if (!exact(page, "generation", "owner", "parts") || !positiveSequence(generation) ||
      !identifier(owner) || !Array.isArray(parts) || parts.length === 0 || parts.length > 8 ||
      !parts.every(part => typeof part === "string")) invalid();
  return { generation, owner, parts };
}

function readPage(record: RecordInput | undefined, batch: Batch, file: AttachmentFile, part: number): string[] {
  if (record?.value == null) return [];
  const { generation, owner, parts } = parseBatchPage(record.value);
  if (generation > batch.generation) invalid();
  if (generation < batch.generation) return [];
  if (owner !== batch.sender) invalid();
  return validateAttachmentPageParts(parts, file.bytes, part, batch.pageParts ?? 4);
}

function pageComplete(record: RecordInput | undefined, batch: Batch, file: AttachmentFile, lastPart: number): boolean {
  return readPage(record, batch, file, lastPart).length === lastPart % (batch.pageParts ?? 4) + 1;
}

function policyRejection(files: AttachmentFile[], guard: RecordInput | undefined, pageParts = 4) {
  const policy = attachmentPolicy(guard);
  if (files.length > policy.maxCount) return "attachment_count_exceeded";
  for (const file of files) {
    const format = attachmentFormat(file.name);
    if (format === "json" && attachmentPartCount(file.bytes) > pageParts) {
      return "attachment_too_large";
    }
    const rejection = attachmentRejection(file, policy);
    if (rejection !== null) return rejection;
  }
  return null;
}

export function stageBatch(
  command: Exclude<BatchCommand, Publish>, record: RecordInput, guards: DataInput["guards"],
  messages: readonly Message<string>[], sender: string,
) {
  if (command.slot !== nextAttachmentSlot(messages) || messages.length >= MAX_MESSAGES) invalid();
  const stored = command.operation === "attachment_write_part" ? guards?.[1] : record;
  const batchState = stored?.value == null ? undefined : parseBatch(stored.value);
  const batch = batchState?.sender === undefined ? undefined : batchState;
  const owned = batch?.sender === sender && batch.token === command.token;
  if (command.operation === "attachment_abort") {
    return reply({ status: "cancelled" }, owned ? { ...batch, startedAt: 0 } : null);
  }
  if (command.operation === "attachment_prepare") {
    if (!guards?.[2]) invalid();
    if ((batch && active(batch)) || smallAttachmentActive(guards[2])) return reply({ status: "busy" });
    const rejection = policyRejection(command.files, guards[1], command.pageParts);
    if (rejection) return reply({ status: rejection });
    if (messages.length + command.files.length > MAX_MESSAGES) return reply({ status: "full" });
    const generation = (batchState?.generation ?? 0) + 1;
    if (!positiveSequence(generation)) invalid();
    return reply({ status: "prepared" }, { generation, sender, token: command.token, startedAt: Date.now(), ...(command.pageParts ? { pageParts: command.pageParts } : {}), files: command.files });
  }
  if (!batch || !owned || !active(batch)) invalid();
  if (command.operation === "attachment_renew") {
    const { index, part } = command;
    const file = batch.files[index];
    if (!file || batch.pageParts !== command.pageParts || part >= attachmentPartCount(file.bytes) ||
        !pageComplete(guards?.[2], batch, file, part)) invalid();
    const progress = batch.files.slice(0, index).reduce((sum, entry) => sum + attachmentPartCount(entry.bytes), part + 1);
    if (progress <= (batch.progress ?? 0)) invalid();
    const rejection = policyRejection(batch.files, guards?.[1], batch.pageParts);
    if (rejection) return reply({ status: rejection });
    return reply({ status: "renewed" }, { ...batch, progress, startedAt: Date.now() });
  }
  if ((batch.pageParts === 8) !== (command.page === true)) invalid();
  const { index, part, data, previous } = command;
  const file = batch.files[index];
  if (!file) invalid();
  const incoming = command.page ? attachmentPageParts(data, file.bytes, part) :
    isAttachmentPart(data, file.bytes, part) ? [data] : null;
  if (!incoming) invalid();
  const rejection = policyRejection(batch.files, guards?.[2], batch.pageParts);
  if (rejection) return reply({ status: rejection });
  const offset = part % (batch.pageParts ?? 4);
  let previousPart: string | undefined;
  if (offset === 0 && (index > 0 || part > 0)) {
    const priorFile = part === 0 ? batch.files[index - 1]! : file;
    const priorPart = part === 0 ? attachmentPartCount(priorFile.bytes) - 1 : part - 1;
    const prior = readPage(guards?.[3], batch, priorFile, priorPart);
    if ((part === 0 && previous !== priorPart) || prior.length !== priorPart % (batch.pageParts ?? 4) + 1) invalid();
    if (part > 0) previousPart = prior.at(-1);
  }
  const parts = readPage(record, batch, file, part);
  const receipt = { status: "staged", index, part };
  if (offset > parts.length) invalid();
  for (let i = 0; i < incoming.length && offset + i < parts.length; i++) {
    if (parts[offset + i] !== incoming[i]) invalid();
  }
  if (offset + incoming.length <= parts.length) return reply(receipt);
  const added = parts.length ? incoming.slice(parts.length - offset) : incoming;
  const format = attachmentFormat(file.name);
  const complete = part + incoming.length === attachmentPartCount(file.bytes);
  const prior = parts.at(-1) ?? previousPart;
  parts.push(...added);
  if (format === "txt" || format === "csv") {
    checkText(added, prior, complete);
  } else if (format === "json" ? complete : part === 0) {
    checkFile({ ...file, parts });
  }
  return reply(receipt, { generation: batch.generation, owner: sender, parts });
}

export function commitBatch<Sender extends string>(
  command: Publish, guards: DataInput["guards"], messages: Message<Sender>[],
  sender: string, caller: Sender, displaySender: (sender: Sender) => string, joinedThrough: number,
) {
  const batch = getBatch(guards?.[1]);
  const { slot, token, index, part } = command;
  if (!batch || batch.sender !== sender || batch.token !== token || batch.pageParts !== command.pageParts) invalid();
  const file = batch.files[index];
  if (!file || index !== batch.files.length - 1 || part !== attachmentPartCount(file.bytes) - 1 ||
      !pageComplete(guards?.[2], batch, file, part)) invalid();
  const first = messages.findIndex(message => message.from === caller && message.token === token);
  const known = first >= 0;
  if (!known && (!active(batch) || slot !== nextAttachmentSlot(messages))) invalid();
  return publishAttachments(batch.files, slot, token, guards?.[0], messages, sender, caller, displaySender, joinedThrough, known, first, undefined, batch.pageParts);
}

type ReadRange = { part: number; page: boolean };

export function selectBatchPart(conversation: string, { part, page }: ReadRange, sender: string, token: string, ref: AttachmentReference) {
  const slot = ref.batchSlot ?? ref.slot;
  const stride = ref.paged === 8 ? 8 : 4;
  const records = [batchRecord(conversation, slot)];
  const end = Math.min(attachmentPartCount(ref.bytes), part + (page ? WIDGET_ATTACHMENT_PAGE_PARTS : 1));
  for (let start = part; start < end; start += stride) {
    records.push(partRecord(conversation, slot, ref.slot - slot, start, stride));
  }
  return {
    dataVersion: 1 as const,
    records,
    context: JSON.stringify({ sender, token, ref }),
  };
}

export function readBatchPart(
  projection: NonNullable<DataInput["projection"]>, ref: AttachmentReference, sender: string, token: string, { part, page }: ReadRange,
) {
  const [storage, ...records] = projection.values;
  const batch = getBatch({ value: storage! });
  const index = ref.slot - (ref.batchSlot ?? ref.slot);
  const file = batch?.files[index];
  if (!batch || !file || batch.sender !== sender || (batch.pageParts ?? true) !== ref.paged || token !== itemToken(batch.token, index) ||
      file.bytes !== ref.bytes || file.sha256 !== ref.sha256 || file.name !== ref.name) invalid();
  const stride = batch.pageParts ?? 4;
  const count = Math.min(page ? WIDGET_ATTACHMENT_PAGE_PARTS : 1, attachmentPartCount(file.bytes) - part);
  if (count < 1 || records.length !== Math.ceil(count / stride)) invalid();
  const parts = records.flatMap((value, offset) => readPage({ value }, batch, file, part + offset * stride));
  const data = page ? parts.join("") : parts[part % stride];
  if (data === undefined || (page && parts.length !== count)) invalid();
  return reply({ part, data });
}
