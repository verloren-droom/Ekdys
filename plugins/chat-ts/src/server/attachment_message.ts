import type { DataInput, JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { attachmentFormat, ATTACHMENT_MESSAGE, type AttachmentReference } from "../shared/attachments.js";
import { applyMessage, type Message } from "./message.js";
import { attachmentPolicy, messagePolicy } from "./moderation.js";
import { invalid, object } from "./records.js";

type RecordInput = NonNullable<DataInput["record"]>;

export function itemToken(token: string, index: number): string {
  const last = Number.parseInt(token.slice(-1), 16);
  return token.slice(0, -1) + (last ^ index).toString(16);
}

export function nextAttachmentSlot(messages: readonly Message<string>[]): number {
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index]!;
    const slot = message.attachment?.slot ?? message.attachmentSlot;
    if (slot !== undefined) return slot + 1;
  }
  return 1;
}

export function attachmentRejection(
  reference: Pick<AttachmentReference, "name" | "bytes">, { formats, maxBytes }: ReturnType<typeof attachmentPolicy>,
) {
  if (!formats.includes(attachmentFormat(reference.name))) return "format_disabled";
  return maxBytes !== null && reference.bytes > maxBytes ? "attachment_too_large" : null;
}

export function publishAttachments<File extends Pick<AttachmentReference, "name" | "bytes" | "sha256">, Sender extends string>(
  files: File[], slot: number, token: string, guard: RecordInput | undefined,
  messages: Message<Sender>[], sender: string, caller: Sender, displaySender: (sender: Sender) => string, joinedThrough: number,
  known: boolean, first: number, check?: (file: File) => void, pageParts?: 8,
): { response: JsonValue; messages?: Message<Sender>[] } {
  const policy = attachmentPolicy(guard);
  if (!known && files.length > policy.maxCount) return { response: { status: "attachment_count_exceeded" } };
  const draft = messages.slice();
  const receipts: JsonValue[] = [];
  const sendPolicy = messagePolicy(guard, sender);
  for (const [index, file] of files.entries()) {
    if (!known) {
      const status = attachmentRejection(file, policy);
      if (status !== null) return { response: { status } };
      check?.(file);
    }
    const attachment: AttachmentReference = { slot: slot + index, bytes: file.bytes, sha256: file.sha256,
      ...(index === 0 ? {} : { batchSlot: slot }), ...(file.name === undefined ? {} : { name: file.name }),
      ...(check === undefined ? { paged: pageParts ?? true } : {}) };
    if (known && (draft[first + index]?.attachment?.slot !== attachment.slot ||
        draft[first + index]?.attachment?.batchSlot !== attachment.batchSlot)) invalid();
    const result = applyMessage(draft, {
      operation: "send", token: itemToken(token, index), text: ATTACHMENT_MESSAGE, attachment,
    }, caller, displaySender, joinedThrough, sendPolicy);
    const response = object(result.response);
    if (typeof response.status !== "string") invalid();
    if (response.status !== "sent" || (known && result.changed) || (!known && !result.changed)) {
      return { response: { status: response.status === "sent" ? "token_conflict" : response.status } };
    }
    receipts.push(response);
  }
  return { response: { status: "sent", receipts }, ...(known ? {} : { messages: draft }) };
}
