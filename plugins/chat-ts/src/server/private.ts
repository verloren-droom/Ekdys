import { attachmentCommand, commitAttachments, attachmentTransfer, selectAttachment, selectAttachmentPart } from "./attachments.js";
import { batchCommand, commitBatch, selectBatch, stageBatch } from "./attachment_batches.js";
import { parseJsonValue, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { applyMessage, conversationWindow, directorySummary, eraseMessages, markRead, messageCommand, parseMessages, preview, unread, type Message } from "./message.js";
import { account, cursor, exact, invalid, object, pair, reply, select, type Fields } from "./records.js";
import { MODERATION, guardsMessage, messagePolicy, attachmentPolicy } from "./moderation.js";
import { areFriends, FRIENDS_RECORD } from "./friends.js";

type Side = "first" | "second";
type Relation = "none" | "active" | "archived" | "closed" | Side;
type Conversation = { relation: Relation; read: Record<Side, number>; messages: Message<Side>[] };

function isSide(value: unknown): value is Side {
  return value === "first" || value === "second";
}

function conversation(value: string | null): Conversation {
  if (value === null) return { relation: "none", read: { first: 0, second: 0 }, messages: [] };
  const state = object(parseJsonValue(value));
  const { relation } = state;
  if (!exact(state, "relation", "read", "messages") ||
      (relation !== "none" && relation !== "active" && relation !== "archived" && relation !== "closed" && !isSide(relation))) invalid();
  const messages = parseMessages(state.messages, isSide);
  const read = object(state.read);
  if (!exact(read, "first", "second") ||
      !cursor(read.first, messages.length) || !cursor(read.second, messages.length)) invalid();
  return { relation, read: { first: read.first, second: read.second }, messages };
}

export function erasePrivateAccount(value: string, target: Side): Conversation | undefined {
  const state = conversation(value);
  const changed = eraseMessages(state.messages, target);
  const relation = readable(state) ? "archived" : "closed";
  if (!changed && state.read[target] === 0 && state.relation === relation) return undefined;
  state.read[target] = 0;
  state.relation = relation;
  return state;
}

function readable(state: Conversation): boolean {
  return state.relation === "active" || state.relation === "archived";
}

function relationStatus(relation: Relation, caller: Side) {
  if (!isSide(relation)) return relation;
  return relation === caller ? "outgoing" : "incoming";
}

export function privateSummary(value: string | null, caller: string, peer: string) {
  const state = conversation(value);
  const side = caller < peer ? "first" : "second";
  return readable(state) ? directorySummary(state.messages, side, state.read[side], 0) : {};
}

export function privateUnread(peer: string, caller: string, record: DataInput["record"]) {
  const [first, second] = pair(caller, peer);
  if (record === undefined) return select(first + second);
  const state = conversation(record.value);
  if (!readable(state)) invalid();
  const side = caller === first ? "first" : "second";
  return reply({ count: String(unread(state.messages, side, state.read[side])) });
}

export function privateChat(fields: Fields, from: string, record: DataInput["record"], guards: DataInput["guards"]) {
  const peer = account(fields.peer, "user:");
  const [first, second] = pair(from, peer);
  const caller = from === first ? "first" : "second";
  const displaySender = (side: Side) => `user:${side === "first" ? first : second}`;

  const guard = guards?.[0];
  const batch = batchCommand(fields, "peer");
  if (batch !== undefined) {
    const conversationKey = first + second;
    if (record === undefined) return selectBatch(batch, conversationKey);
    const value = (batch.operation === "attachment_publish" ? record : guard)?.value;
    if (value == null) invalid();
    const state = conversation(value);
    if (state.relation !== "active") invalid();
    if (batch.operation !== "attachment_publish") return stageBatch(batch, record, guards, state.messages, from);
    const result = commitBatch(batch, guards, state.messages, from, caller, displaySender, 0);
    return reply(result.response, result.messages === undefined ? null : { ...state, messages: result.messages });
  }
  const attachment = attachmentCommand(fields, "peer");
  if (attachment !== undefined) {
    const conversationKey = first + second;
    if (record === undefined) return selectAttachment(attachment, conversationKey);
    const messageRecord = attachment.operation !== "attachment_append" && attachment.operation !== "attachment_cancel";
    const value = (messageRecord ? record : guard)?.value;
    if (value == null) invalid();
    const state = conversation(value);
    if (!readable(state) || state.relation === "archived" && attachment.operation !== "attachment_read") invalid();
    const joinedThrough = 0;
    if (attachment.operation === "attachment_read") {
      return selectAttachmentPart(attachment, conversationKey, state.messages, joinedThrough, side => side === "first" ? first : second, record.fileTransferLimit);
    }
    if (attachment.operation !== "attachment_send") {
      return attachmentTransfer(attachment, record, state.messages, from,
        attachment.operation === "attachment_slot" ? guard : guards?.[1], guard, guards?.[2]);
    }
    const result = commitAttachments(attachment, guards?.[1], guard, state.messages, from, caller, displaySender, joinedThrough);
    return reply(result.response, result.messages === undefined ? null : { ...state, messages: result.messages });
  }
  switch (fields.operation) {
    case "open": {
      const acknowledge = fields.acknowledge === true;
      if (!exact(fields, "operation", "peer", ...(acknowledge ? ["acknowledge"] : []))) invalid();
      if (record === undefined) return select(first + second, FRIENDS_RECORD, MODERATION);
      if (guard === undefined) invalid();
      const state = conversation(record.value);
      const window = () => conversationWindow(
        state.messages, { kind: "before", cursor: null }, caller, state.read[caller], displaySender, 0, attachmentPolicy(guards?.[1]),
      );
      if (readable(state)) {
        if (!acknowledge || state.read[caller] === state.messages.length) return reply(window());
        state.read[caller] = state.messages.length;
        return reply(window(), state);
      }
      if (record.value !== null || !areFriends(guard.value, from, [peer])) invalid();
      state.relation = "active";
      return reply(window(), state);
    }
    case "status":
    case "invite":
    case "accept":
    case "decline":
    case "cancel":
    case "leave": {
      if (!exact(fields, "operation", "peer")) invalid();
      if (record === undefined) return select(first + second);
      const state = conversation(record.value);
      if (state.relation === "archived" || state.relation === "closed") {
        if (fields.operation === "status") return reply({ status: "none" });
        invalid();
      }
      const status = relationStatus(state.relation, caller);
      let relation: Relation;
      switch (fields.operation) {
        case "status": return reply({ status });
        case "invite":
          if (status !== "none") return reply({ status });
          relation = caller;
          break;
        case "accept":
          if (status !== "incoming") return invalid();
          relation = "active";
          break;
        case "decline":
          if (status !== "incoming") return invalid();
          relation = "none";
          break;
        case "cancel":
          if (status !== "outgoing") return invalid();
          relation = "none";
          break;
        case "leave":
          if (status !== "active") return invalid();
          relation = "none";
          break;
      }
      state.relation = relation;
      return reply({ status: relationStatus(relation, caller) }, state);
    }
  }

  const command = messageCommand(fields, "peer");
  if (record === undefined) {
    return select(first + second, guardsMessage(command.operation) || command.operation === "conversation_window" ? MODERATION : undefined);
  }
  const state = conversation(record.value);
  if (!readable(state) || state.relation === "archived" && command.operation === "send") invalid();
  const { messages, read } = state;
  if (command.operation === "conversation_window") {
    const advanced = command.acknowledge && read[caller] < messages.length;
    if (advanced) read[caller] = messages.length;
    return reply(conversationWindow(messages, command.position, caller, read[caller], displaySender, 0, attachmentPolicy(guard)), advanced ? state : null);
  }
  if (command.operation === "conversation_preview") {
    return reply(preview(messages, caller, read[caller], displaySender, 0, command.metadataOnly));
  }
  if (command.operation === "read_status" || command.operation === "mark_read") {
    const readThrough = markRead(command, read[caller], messages.length);
    const peerThrough = read[caller === "first" ? "second" : "first"];
    let lastReadByPeer = peerThrough;
    while (lastReadByPeer > 0 && messages[lastReadByPeer - 1]?.from !== caller) {
      lastReadByPeer -= 1;
    }
    const response = { readThrough, unreadCount: unread(messages, caller, readThrough), lastReadByPeer };
    if (readThrough === read[caller]) return reply(response);
    read[caller] = readThrough;
    return reply(response, state);
  }
  const result = applyMessage(messages, command, caller, displaySender, 0, messagePolicy(guard, from));
  return reply(result.response, result.changed ? state : null);
}
