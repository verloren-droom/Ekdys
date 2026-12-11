import { readAttachmentPart } from "./attachments.js";
import {
  parseJsonValue,
  utf8Bytes,
  type AppInput,
  type AppOutput,
  type DataHandler,
} from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { conversationUnread, savedConversations } from "./conversations.js";
import { friends } from "./friends.js";
import { groups, readGroupMetadata } from "./groups.js";
import { privateChat } from "./private.js";
import { account, exact, identifier, invalid, object } from "./records.js";
import { MODERATION } from "./moderation.js";
import { manageChat } from "./admin.js";
import { language } from "./language.js";
import { MAX_REQUEST_BYTES } from "../shared/limits.js";
import { evaluateAccountDeletion, type AccountDeletionInput } from "./account_deletion.js";

const data: DataHandler = input => {
  const result = evaluate(input);
  if (input.request.action !== "chat" || !("response" in result) ||
      typeof result.response !== "string") return result;
  const body = object(parseJsonValue(result.response));
  const refs = new Set<string>();
  const historyRefs = new Set<string>();
  function add(value: unknown, target = refs) {
    if (typeof value !== "string") return;
    const id = value.startsWith("user:") || value.startsWith("peer:") ? value.slice(5) : value;
    if (identifier(id) && id !== "0".repeat(32)) target.add("user:" + id);
  }
  if (body.status === "sent") add(input.request.source.slice("subject:".length));
  if (body.status === "none" || body.status === "incoming" || body.status === "outgoing" || body.status === "friend") {
    add(object(parseJsonValue(input.request.value)).peer);
  }
  if (Array.isArray(body.messages)) {
    for (const row of body.messages) {
      const message = object(row);
      add(message.sender, historyRefs);
      if (message.reference !== undefined) add(object(message.reference).sender, historyRefs);
    }
  }
  if (Array.isArray(body.entries)) {
    for (const row of body.entries) {
      const entry = object(row);
      add(entry.peer ?? (typeof entry.key === "string" && entry.key.startsWith("peer:") ? entry.key : undefined));
    }
  }
  if (Array.isArray(body.members)) {
    for (const row of body.members) add(typeof row === "string" ? row : object(row).id);
  }
  // The response still has to fit the storage transform budget. Keep the
  // authorized body intact and attach as many display names as it can carry.
  const count = Math.min(20, Math.floor((2048 - 44 - utf8Bytes(result.response)) / 40));
  if (count <= 0 || (!refs.size && !historyRefs.size)) return result;
  const history = [...historyRefs].slice(0, count);
  const names = [...refs].filter(id => !historyRefs.has(id)).slice(0, count - history.length);
  return { ...result, response: JSON.stringify({
    ...body, ...(history.length ? { accountHistoryRefs: history } : {}),
    ...(names.length ? { accountNameRefs: names } : {}),
  }) };
};

const evaluate: DataHandler = ({ request, record, guards, projection }) => {
  if (record?.fileTransferLimit !== undefined && guards) {
    guards = guards.map(guard => ({ ...guard, fileTransferLimit: record.fileTransferLimit }));
  }
  const fields = object(parseJsonValue(request.value));
  if (request.action === "admin" && request.source === "administrator") {
    return manageChat(fields, record);
  }
  const caller = account(request.source, "subject:");
  if (request.action === "plugin-api") {
    if (!exact(fields, "api", "operation", "input")) invalid();
    if (fields.api !== "conversation") invalid();
    const { operation } = fields;
    const input = object(fields.input);
    if (operation === "group-overview" && exact(input, "group")) {
      return readGroupMetadata(operation, input.group, caller, record);
    }
    if (operation === "unread-by-key" && exact(input, "key")) {
      return conversationUnread(input.key, caller, record);
    }
    invalid();
  }
  if (request.action !== "chat") invalid();
  if (!(fields.operation === "attachment_write_part" && fields.page === true) && utf8Bytes(request.value) > MAX_REQUEST_BYTES) invalid();
  if (projection && fields.operation === "attachment_read") return readAttachmentPart(fields, projection);
  switch (fields.operation) {
    case "conversation_list":
    case "conversation_add":
    case "conversation_save":
    case "conversation_remove":
      return savedConversations(fields, caller, record, guards?.[0], projection);
  }
  if (typeof fields.operation === "string" && fields.operation.startsWith("friend_")) {
    return friends(fields, caller, record);
  }
  const result = Object.hasOwn(fields, "group")
    ? groups(fields, caller, record, guards)
    : privateChat(fields, caller, record, guards);
  const operation = fields.operation;
  if (typeof operation === "string" && (operation === "open" || operation === "conversation_window" || operation.startsWith("attachment_"))
      && "operation" in result && result.operation === "transform" && (operation === "attachment_read" || result.guards?.includes(MODERATION))) {
    return { ...result, fileTransferPolicy: true };
  }
  return result;
};

function handle(input: AppInput | Parameters<DataHandler>[0] | AccountDeletionInput) {
  if ("accountDeletionVersion" in input) return evaluateAccountDeletion(input);
  if ("dataVersion" in input) return data(input);
  if (input.event !== null) invalid();
  const messages = language();
  return {
    eventVersion: 1,
    state: null,
    view: {
      inputBinding: "view",
      text: messages.serviceTitle,
      input: { id: "chat", label: messages.serviceInput, maxBytes: MAX_REQUEST_BYTES, attachmentPages: true },
      items: [],
    },
    events: [],
  } satisfies AppOutput;
}

Object.assign(globalThis, { handle });
