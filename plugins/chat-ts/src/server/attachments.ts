import { parseJsonValue, utf8Bytes, WIDGET_ATTACHMENT_PAGE_PARTS, type DataInput, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { attachmentFormat, attachmentPartCount, isAttachmentPart, parseAttachmentReference, MAX_ATTACHMENT_COUNT, SMALL_ATTACHMENT_BYTES, isAttachmentSha256, isAttachmentName } from "../shared/attachments.js";
import { MAX_MESSAGES } from "../shared/limits.js";
import type { Message } from "./message.js";
import { MODERATION, attachmentPolicy } from "./moderation.js";
import { cursor, exact, identifier, invalid, object, positiveSequence, reply, select, type Fields } from "./records.js";
import { batchRecord, batchIsActive, selectBatchPart, readBatchPart } from "./attachment_batches.js";
import { checkFile, checkImageHeader } from "./attachment_format.js";
import { attachmentKey, expired, storedAttachment, type StoredAttachment, type StoredFile } from "./attachment_records.js";
import { attachmentRejection, itemToken, nextAttachmentSlot, publishAttachments } from "./attachment_message.js";

type RecordInput = NonNullable<DataInput["record"]>;
type ReadAttachment = { operation: "attachment_read"; sequence: number; slot: number; part: number; page: boolean };
type AttachmentCommand =
  | { operation: "attachment_slot"; count: number }
  | { operation: "attachment_append"; slot: number; token: string; count: number; index: number; part: number; bytes: number; data: string; sha256: string; name?: string }
  | { operation: "attachment_send"; slot: number; token: string; count: number }
  | { operation: "attachment_cancel"; slot: number; token: string }
  | ReadAttachment;

// Allow space for the request and its metadata alongside the escaped record values.
const MAX_ATTACHMENT_RECORD_INPUT_BYTES = 60 * 1024;

export function attachmentCommand(fields: Fields, selector: "group" | "peer"): AttachmentCommand | undefined {
  const { operation, slot, token, part, bytes, data, sequence, sha256, name, count, index } = fields;
  const keys = ["operation", selector];
  switch (operation) {
    case "attachment_slot":
      if (exact(fields, ...keys, "count") && positiveSequence(count, MAX_ATTACHMENT_COUNT)) return { operation, count };
      break;
    case "attachment_append":
      if (exact(fields, ...keys, "slot", "token", "count", "index", "part", "bytes", "data", "sha256", ...(name === undefined ? [] : ["name"])) &&
          positiveSequence(slot, MAX_MESSAGES) && identifier(token) && positiveSequence(count, MAX_ATTACHMENT_COUNT) && cursor(index, count - 1) && cursor(part) &&
          positiveSequence(bytes, SMALL_ATTACHMENT_BYTES) && isAttachmentSha256(sha256) && (name === undefined || isAttachmentName(name)) && isAttachmentPart(data, bytes, part)) {
        return { operation, slot, token, count, index, part, bytes, data, sha256, ...(name === undefined ? {} : { name }) };
      }
      break;
    case "attachment_send":
      if (exact(fields, ...keys, "slot", "token", "count") && positiveSequence(slot, MAX_MESSAGES) &&
          identifier(token) && positiveSequence(count, MAX_ATTACHMENT_COUNT)) return { operation, slot, token, count };
      break;
    case "attachment_cancel":
      if (exact(fields, ...keys, "slot", "token") && positiveSequence(slot, MAX_MESSAGES) && identifier(token)) {
        return { operation, slot, token };
      }
      break;
    case "attachment_read":
      if (exact(fields, ...keys, "sequence", "slot", "part", ...(fields.page === true ? ["page"] : [])) &&
          positiveSequence(sequence, MAX_MESSAGES) && positiveSequence(slot, MAX_MESSAGES) && cursor(part) &&
          (fields.page !== true || part % WIDGET_ATTACHMENT_PAGE_PARTS === 0)) {
        return { operation, sequence, slot, part, page: fields.page === true };
      }
      break;
    default: return undefined;
  }
  return invalid();
}

export function selectAttachment(command: AttachmentCommand, conversation: string) {
  if (command.operation === "attachment_slot") return select(conversation, MODERATION);
  if (command.operation === "attachment_read") return select(conversation);
  const attachment = attachmentKey(conversation, command.slot);
  return command.operation === "attachment_send"
    ? select(conversation, MODERATION, attachment)
    : select(attachment, conversation, command.operation === "attachment_append" ? MODERATION : undefined,
      command.operation === "attachment_append" ? batchRecord(conversation, command.slot) : undefined);
}

function fileAt(stored: StoredAttachment, index: number): StoredFile | undefined {
  return index === 0 ? stored : stored.batch?.files[index - 1];
}

export function selectAttachmentPart<Sender extends string>(
  command: ReadAttachment, conversation: string, messages: readonly Message<Sender>[],
  joinedThrough: number, senderId: (sender: Sender) => string, fileTransferLimit?: string,
) {
  const { slot, sequence, part } = command;
  const message = messages[sequence - 1];
  const ref = message?.attachment;
  if (sequence <= joinedThrough || message?.text == null || !ref ||
      (ref.batchSlot ?? ref.slot) !== slot || part >= attachmentPartCount(ref.bytes)) invalid();
  if (fileTransferLimit !== undefined && ref.bytes > Number(fileTransferLimit)) return reply({ status: "attachment_too_large" });
  if (ref.paged) return selectBatchPart(conversation, command, senderId(message.from), message.token, ref);
  return {
    dataVersion: 1 as const,
    records: [attachmentKey(conversation, slot)],
    context: JSON.stringify({ sender: senderId(message.from), token: message.token, ref }),
  };
}

export function readAttachmentPart(fields: Fields, projection: NonNullable<DataInput["projection"]>) {
  const command = attachmentCommand(fields, Object.hasOwn(fields, "group") ? "group" : "peer");
  if (command?.operation !== "attachment_read") invalid();
  const { sender, token, ref: raw } = object(parseJsonValue(projection.context));
  const ref = parseAttachmentReference(raw);
  const { slot, part } = command;
  if (!identifier(sender) || !identifier(token) || !ref ||
      (ref.batchSlot ?? ref.slot) !== slot) invalid();
  if (ref.paged) return readBatchPart(projection, ref, sender, token, command);
  if (projection.values.length !== 1) invalid();
  const stored = storedAttachment({ value: projection.values[0]! });
  if (!stored || stored.sender !== sender) invalid();
  const index = ref.slot - slot;
  const file = fileAt(stored, index);
  if (!file || token !== itemToken(stored.token, index) ||
      ref.bytes !== file.bytes || ref.sha256 !== file.sha256 || ref.name !== file.name ||
      file.parts.length !== attachmentPartCount(file.bytes) || part >= file.parts.length) invalid();
  return reply({ part, data: command.page ? file.parts.join("") : file.parts[part]! });
}

/** The enclosing conversation has already verified the live caller's membership. */
export function attachmentTransfer(
  command: Exclude<AttachmentCommand, { operation: "attachment_send" | "attachment_read" }>, record: RecordInput,
  messages: readonly Message<string>[], sender: string,
  policyGuard: RecordInput | undefined, conversationGuard: RecordInput | undefined, batchGuard?: RecordInput,
) {
  const next = nextAttachmentSlot(messages);
  if (command.operation === "attachment_slot") {
    const { maxCount } = attachmentPolicy(policyGuard);
    if (command.count > maxCount) return reply({ status: "attachment_count_exceeded" });
    return reply(messages.length + command.count > MAX_MESSAGES ? { status: "full" } : { slot: next });
  }
  const stored = storedAttachment(record);
  if (command.slot !== next || messages.length === MAX_MESSAGES) invalid();
  const owned = stored?.sender === sender && stored.token === command.token;
  if (command.operation === "attachment_cancel") {
    return reply({ status: "cancelled" }, owned ? { cancelled: true } : null);
  }
  if (batchIsActive(batchGuard)) return reply({ status: "busy" });
  const policy = attachmentPolicy(policyGuard);
  if (command.count > policy.maxCount) return reply({ status: "attachment_count_exceeded" });
  if (messages.length + command.count > MAX_MESSAGES) return reply({ status: "full" });
  const rejection = attachmentRejection(command, policy);
  if (rejection !== null) return reply({ status: rejection });
  const { index, part, data, bytes, sha256, name } = command;
  if (part === 0) checkImageHeader(attachmentFormat(name), data);
  const firstPart = () => ({ bytes, sha256, parts: [data], ...(name === undefined ? {} : { name }) });
  const receipt = { status: "staged", index, part };
  const stage = (value: StoredAttachment) => {
    const result = reply(receipt, { ...value, startedAt: Date.now() });
    const inputBytes = utf8Bytes(JSON.stringify([
      conversationGuard?.value, policyGuard?.value, result.value,
    ]));
    return inputBytes > MAX_ATTACHMENT_RECORD_INPUT_BYTES ? reply({ status: "full" }) : result;
  };
  if (index === 0 && part === 0 && !owned) {
    if (stored && !expired(stored)) return reply({ status: "busy" });
    return stage({
      sender, token: command.token, startedAt: Date.now(), ...firstPart(),
      ...(command.count === 1 ? {} : { batch: { count: command.count, files: [] } }),
    });
  }
  if (!stored || !owned || expired(stored) || (stored.batch?.count ?? 1) !== command.count) invalid();
  const file = fileAt(stored, index);
  if (!file) {
    const batch = stored.batch;
    const previous = fileAt(stored, index - 1);
    if (!batch || index !== batch.files.length + 1 || part !== 0 ||
        !previous || previous.parts.length !== attachmentPartCount(previous.bytes)) invalid();
    batch.files.push(firstPart());
    return stage(stored);
  }
  if (file.bytes !== bytes || file.sha256 !== sha256 || file.name !== name) invalid();
  if (file.parts[part] === data) return reply(receipt);
  if (part !== file.parts.length) invalid();
  file.parts.push(data);
  return stage(stored);
}

export function commitAttachments<Sender extends string>(
  command: Extract<AttachmentCommand, { operation: "attachment_send" }>, record: RecordInput | undefined,
  guard: RecordInput | undefined, messages: Message<Sender>[], sender: string, caller: Sender,
  displaySender: (sender: Sender) => string, joinedThrough: number,
): { response: JsonValue; messages?: Message<Sender>[] } {
  const { slot, token, count } = command;
  const first = messages.findIndex(message => message.from === caller && message.token === token);
  const known = first >= 0;
  if (!record) invalid();
  const stored = storedAttachment(record);
  if (!stored || stored.sender !== sender || stored.token !== token ||
      (stored.batch?.count ?? 1) !== count || (!known && (expired(stored) || slot !== nextAttachmentSlot(messages)))) invalid();
  const files = [stored, ...stored.batch?.files ?? []];
  if (files.length !== count || files.some(file => file.parts.length !== attachmentPartCount(file.bytes))) invalid();
  return publishAttachments(files, slot, token, guard, messages, sender, caller, displaySender, joinedThrough,
    known, first, checkFile);
}
