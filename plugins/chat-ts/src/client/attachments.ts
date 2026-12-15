import { attachmentPageParts, parseJsonValue, WIDGET_ATTACHMENT_PAGE_PARTS, type JsonValue, type WidgetInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import {
  MAX_ATTACHMENT_COUNT, SMALL_ATTACHMENT_BYTES, attachmentPartCount, isAttachmentPart,
  parseAttachmentFile, parseAttachmentReference, type AttachmentFile,
} from "../shared/attachments.js";
import { MAX_MESSAGES } from "../shared/limits.js";

export const sendAttachment = "send-attachment";
export const readAttachment = "read-attachment";

type Selector = { group: string } | { peer: string };
export type AttachmentUpload = {
  conversation: string;
  token: string;
  slot: number;
  count: number;
  files?: AttachmentFile[];
  pageParts?: 8;
};

export function attachmentAction(
  input: WidgetInput, selector: Selector, conversation: string,
  draft: AttachmentUpload | undefined, attachmentFor: (id: string) => { slot: number; bytes: number } | undefined,
) {
  const event = input.event;
  if (event === null || event.value === undefined) return null;
  const request = (operation: string, fields: Record<string, JsonValue> = {}) => ({
    accountRequest: JSON.stringify({ operation, ...selector, ...fields }),
  });
  const stage = (operation: string, fields: Record<string, JsonValue>, index: number, part: number) => ({
    ...request(operation, fields),
    ...(input.account?.matchStagingReceipt ? { stagingReceipt: JSON.stringify({ status: "staged", index, part }) } : {}),
  });
  const result = input.accountResult;
  const response = result && "value" in result ? parseJsonValue(result.value) : null;
  const body = response !== null && typeof response === "object" && !Array.isArray(response) ? response : null;

  if ((event.action === sendAttachment || event.action === readAttachment) && body?.status === "attachment_too_large") {
    return { actionRejected: "file_transfer_too_large" as const };
  }
  if (event.action === readAttachment) {
    const match = /^(m[1-9][0-9]*):(0|[1-9][0-9]*)(:page)?$/u.exec(event.value);
    if (!match) return null;
    const id = match[1]!;
    const part = Number(match[2]);
    const page = match[3] !== undefined;
    if (page && part % WIDGET_ATTACHMENT_PAGE_PARTS !== 0) return null;
    const attachment = attachmentFor(id);
    if (!attachment || !Number.isSafeInteger(part) || part >= attachmentPartCount(attachment.bytes)) return null;
    if (result === undefined) {
      return { ...request("attachment_read", { sequence: Number(id.slice(1)), slot: attachment.slot, part, ...(page ? { page } : {}) }),
        ...(input.account?.readAttachmentPart ? { readPart: part } : {}) };
    }
    const data = body?.data;
    if (result.status !== "read" || body?.part !== part || typeof data !== "string") return null;
    if (page ? !attachmentPageParts(data, attachment.bytes, part) : !isAttachmentPart(data, attachment.bytes, part)) return null;
    return { attachmentPart: data };
  }

  const command = parseJsonValue(event.value);
  if (!Array.isArray(command)) return null;
  const [operation, token] = command;
  if (typeof token !== "string" || !/^[a-f0-9]{32}$/u.test(token)) return null;
  if (operation === "start") {
    const count = command[2];
    if (command.length !== 3 || typeof count !== "number" || !Number.isInteger(count) ||
        count < 1 || count > MAX_ATTACHMENT_COUNT) return null;
    if (result === undefined) return request("attachment_slot", { count });
    const slot = body?.slot;
    if (result.status !== "read" || typeof slot !== "number" || !Number.isInteger(slot) ||
        slot < 1 || slot + count - 1 > MAX_MESSAGES) return null;
    return { upload: { conversation, token, slot, count } };
  }
  if (draft?.conversation !== conversation || draft.token !== token) return null;
  const { slot, count, files } = draft;
  if (operation === "prepare" || operation === "prepare-pages") {
    const layout = operation === "prepare-pages" ? { pageParts: 8 as const } : {};
    const raw = command[2];
    if (command.length !== 3 || files !== undefined || !Array.isArray(raw) || raw.length !== count) return null;
    const prepared = raw.map(parseAttachmentFile);
    if (!prepared.every(file => file !== null)) return null;
    if (result === undefined) return request("attachment_prepare", { slot, token, files: prepared, ...layout });
    return body?.status === "prepared" ? { upload: { ...draft, files: prepared, ...layout } } : null;
  }
  if (operation === "renew") {
    const [, , index, part] = command;
    if (command.length !== 4 || !files || typeof index !== "number" || !Number.isInteger(index) ||
        !files[index] || typeof part !== "number" || !Number.isSafeInteger(part) ||
        part < 0 || part >= attachmentPartCount(files[index]!.bytes)) return null;
    if (result === undefined) return request("attachment_renew", { slot, token, index, part, ...(draft.pageParts ? { pageParts: draft.pageParts } : {}) });
    return body?.status === "renewed" ? { upload: draft } : null;
  }
  if (operation === "write-part" || operation === "write-page") {
    const [, , index, part, data, previous] = command;
    if (typeof index !== "number" || !Number.isInteger(index) || index < 0 ||
        typeof part !== "number" || files === undefined) return null;
    const file = files[index];
    const page = operation === "write-page";
    if (page !== (draft.pageParts === 8) || !file || typeof data !== "string" ||
        !(page ? attachmentPageParts(data, file.bytes, part) : isAttachmentPart(data, file.bytes, part))) return null;
    const preceding = part === 0 && index > 0 ? attachmentPartCount(files[index - 1]!.bytes) - 1 : undefined;
    if (command.length !== (preceding === undefined ? 5 : 6) || previous !== preceding) return null;
    if (result === undefined) return stage("attachment_write_part", { slot, token, index, part, data, ...(page ? { page: true } : {}), ...(previous === undefined ? {} : { previous }) }, index, part);
    return body?.status === "staged" && body.index === index && body.part === part ? { upload: draft } : null;
  }
  if (operation === "append") {
    const [, , index, part, bytes, data, sha256, name] = command;
    if (bytes === undefined || sha256 === undefined) return null;
    const file = parseAttachmentFile({ bytes, sha256, ...(name === undefined ? {} : { name }) });
    if (files !== undefined || command.length !== (name === undefined ? 7 : 8) ||
        !file || file.bytes > SMALL_ATTACHMENT_BYTES ||
        typeof index !== "number" || !Number.isInteger(index) || index < 0 || index >= count ||
        typeof part !== "number" || !isAttachmentPart(data, file.bytes, part)) return null;
    if (result === undefined) return stage("attachment_append", { slot, token, count, index, part, ...file, data }, index, part);
    return body?.status === "staged" && body.index === index && body.part === part ? { upload: draft } : null;
  }
  if (command.length !== 2) return null;
  if (operation === "cancel") {
    if (result === undefined) return request(files === undefined ? "attachment_cancel" : "attachment_abort", { slot, token });
    return body?.status === "cancelled" ? { upload: undefined } : null;
  }
  if (operation === "send") {
    if (result === undefined) return files === undefined
      ? request("attachment_send", { slot, token, count })
      : request("attachment_publish", { slot, token, ...(draft.pageParts ? { pageParts: draft.pageParts } : {}), index: count - 1, part: attachmentPartCount(files[count - 1]!.bytes) - 1 });
    if (body?.status !== "sent" || !Array.isArray(body.receipts) || body.receipts.length !== count) return null;
    let previousSequence = 0;
    const receipts = [];
    for (const [index, raw] of body.receipts.entries()) {
      if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
      const { sequence, status } = raw;
      const ref = parseAttachmentReference(raw.attachment);
      const file = files?.[index];
      if (status !== "sent" || typeof sequence !== "number" || !Number.isInteger(sequence) ||
          sequence < slot + index || sequence > MAX_MESSAGES ||
          (index > 0 && sequence !== previousSequence + 1) ||
          !ref || ref.slot !== slot + index || (ref.batchSlot ?? ref.slot) !== slot ||
          ref.paged !== (files ? draft.pageParts ?? true : undefined) ||
          (file && (ref.bytes !== file.bytes || ref.sha256 !== file.sha256 || ref.name !== file.name))) return null;
      receipts.push(raw);
      previousSequence = sequence;
    }
    return { sent: receipts, names: body.accountNames };
  }
  return null;
}
