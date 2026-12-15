import { MAX_RECORD_BYTES, utf8Bytes, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { MAX_ATTACHMENT_COUNT, attachmentPartCount } from "../shared/attachments.js";
import { MAX_MESSAGES } from "../shared/limits.js";
import { parseBatch, parseBatchPage } from "./attachment_batches.js";
import { storedAttachment } from "./attachment_records.js";
import { validateSavedConversations } from "./conversations.js";
import { eraseFriendships, FRIENDS_RECORD } from "./friends.js";
import { eraseGroupAccount } from "./groups.js";
import { eraseMute, MODERATION } from "./moderation.js";
import { erasePrivateAccount } from "./private.js";
import { account, exact, groupId, invalid, object } from "./records.js";

type Decision =
  | { operation: "keep" | "delete" }
  | { operation: "replace"; value: string }
  | { operation: "blocked"; reason: "group_owner" };

function replace(value: JsonValue | undefined): Decision {
  return value === undefined ? { operation: "keep" } : { operation: "replace", value: JSON.stringify(value) };
}

function participants(key: string): [string, string] {
  const first = key.slice(0, 32);
  const second = key.slice(32);
  if (!groupId(first) || !groupId(second) || first >= second) invalid();
  return [first, second];
}

function attachmentParticipants(key: string): [string, string] | undefined {
  if (key.startsWith("group:")) {
    if (!groupId(key.slice(6))) invalid();
    return undefined;
  }
  if (!/^[1-9a-z][0-9a-z]{0,49}$/u.test(key)) invalid();
  let number = 0n;
  for (const digit of key) number = number * 36n + BigInt(Number.parseInt(digit, 36));
  return participants(number.toString(16).padStart(64, "0"));
}

type DeletionRecord = { id: string; value: string };

function attachmentDecision({ id, value }: DeletionRecord, target: string, batchRecord?: DeletionRecord): Decision {
  const packed = /^p:([1-9a-z][0-9a-z]{0,49}):([0-9a-z]{1,2}):([0-9a-z]{1,8})$/u.exec(id);
  if (packed) {
    const item = Number.parseInt(packed[2]!, 36);
    const slot = Math.floor(item / MAX_ATTACHMENT_COUNT) + 1;
    const page = Number.parseInt(packed[3]!, 36);
    id = `batch:${packed[1]}:${slot}:${item % MAX_ATTACHMENT_COUNT}:${page}`;
    if (id.length <= 64 || packed[2] !== item.toString(36) || packed[3] !== page.toString(36)) invalid();
  }
  const match = /^(attachment|batch):(group:[0-9a-f]{32}|[0-9a-z]{1,50}):([1-9][0-9]*)(?::(0|[1-9][0-9]*):(0|[1-9][0-9]*))?$/u.exec(id);
  if (!match) invalid();
  const [, kind, conversation, slot, index, page] = match;
  if (!conversation || Number(slot) > MAX_MESSAGES) invalid();
  const pair = attachmentParticipants(conversation);
  function selected(owner: string) {
    if (pair && !pair.includes(owner)) invalid();
    return owner === target;
  }
  if (kind === "attachment") {
    if (index !== undefined || batchRecord !== undefined) invalid();
    const stored = storedAttachment({ value });
    return { operation: stored && selected(stored.sender) ? "delete" : "keep" };
  }
  if (index === undefined) {
    if (batchRecord !== undefined) invalid();
    const batch = parseBatch(value);
    return batch.sender !== undefined && selected(batch.sender) ? replace({ generation: batch.generation }) : { operation: "keep" };
  }
  if (Number(index) >= MAX_ATTACHMENT_COUNT || Number(page) >= Math.ceil(attachmentPartCount(Number.MAX_SAFE_INTEGER) / 4) ||
      batchRecord?.id !== `batch:${conversation}:${slot}`) invalid();
  const fragment = parseBatchPage(value);
  const batch = parseBatch(batchRecord.value);
  if (fragment.generation > batch.generation ||
      (fragment.generation === batch.generation && fragment.owner !== batch.sender)) invalid();
  return { operation: selected(fragment.owner) ? "delete" : "keep" };
}

function decision(record: DeletionRecord, target: string, batch?: DeletionRecord): Decision {
  const { id, value } = record;
  if (id.startsWith("p:") || id.startsWith("attachment:") || id.startsWith("batch:")) return attachmentDecision(record, target, batch);
  if (batch !== undefined) invalid();
  if (id === FRIENDS_RECORD) return replace(eraseFriendships(value, target));
  if (id === MODERATION) return replace(eraseMute(value, target));
  if (id.startsWith("group:") && groupId(id.slice(6))) {
    const result = eraseGroupAccount(value, target);
    return result === "owner" ? { operation: "blocked", reason: "group_owner" } : replace(result);
  }
  if (id.startsWith("conversations:")) {
    const owner = id.slice("conversations:".length);
    if (!groupId(owner)) invalid();
    if (owner !== target) return { operation: "keep" };
    validateSavedConversations(value, owner);
    return { operation: "delete" };
  }
  const [first, second] = participants(id);
  if (first === target) return replace(erasePrivateAccount(value, "first"));
  if (second === target) return replace(erasePrivateAccount(value, "second"));
  return { operation: "keep" };
}

/** Evaluate records supplied by the maintenance host using the regular storage schema. */
export type AccountDeletionInput = {
  accountDeletionVersion: 1;
  account: string;
  record: DeletionRecord;
  batch?: DeletionRecord;
};

function parseRecord(input: JsonValue | undefined): DeletionRecord {
  const record = object(input);
  const { id, value } = record;
  if (!exact(record, "id", "value") || typeof id !== "string" || id.length > 64 || /[^a-z0-9:]/u.test(id) ||
      typeof value !== "string" || utf8Bytes(value) > MAX_RECORD_BYTES) invalid();
  return { id, value };
}

export function evaluateAccountDeletion(input: AccountDeletionInput): Decision {
  const fields = object(input);
  const hasBatch = Object.hasOwn(fields, "batch");
  if (fields.accountDeletionVersion !== 1 ||
      !exact(fields, "accountDeletionVersion", "account", "record", ...(hasBatch ? ["batch"] : []))) invalid();
  const target = account(fields.account, "user:");
  if (!groupId(target)) invalid();
  return decision(parseRecord(fields.record), target, hasBatch ? parseRecord(fields.batch) : undefined);
}
