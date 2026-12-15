import { parseJsonValue, utf8Bytes, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { account, exact, groupId, identifier, invalid, object, pair, reply, select, type Fields } from "./records.js";
import { friendshipDirectory, FRIENDS_RECORD } from "./friends.js";

import { groupSummary, readGroupMetadata } from "./groups.js";
import { privateSummary, privateUnread } from "./private.js";
import { messageText, normalizeForMatch } from "../shared/text.js";

const MAX_CONVERSATIONS = 24;
const PAGE_SIZE = 8;

type Entry = { key: string; pinned: boolean; muted: boolean };
type Command =
  | { operation: "conversation_list"; after: string | null; requests: boolean; details: boolean; query?: string }
  | { operation: "conversation_save"; key: string; pinned: boolean | undefined; muted: boolean | undefined }
  | { operation: "conversation_remove"; key: string };

function validKey(value: unknown, caller: string): value is string {
  if (typeof value !== "string") return false;
  if (value.startsWith("group:")) return groupId(value.slice(6));
  if (!value.startsWith("peer:")) return false;
  const peer = value.slice(5);
  return identifier(peer) && peer !== caller;
}

export function conversationUnread(key: unknown, caller: string, record: DataInput["record"]) {
  if (!validKey(key, caller)) invalid();
  return key.startsWith("group:")
    ? readGroupMetadata("unread-by-key", key.slice(6), caller, record)
    : privateUnread(key.slice(5), caller, record);
}

function command(fields: Fields, caller: string): Command {
  const { operation, after, pinned, muted } = fields;
  if (operation === "conversation_list") {
    const requests = fields.requests === true;
    const details = fields.details === true;
    const query = fields.query;
    if (exact(fields, "operation", "after", ...(requests ? ["requests"] : []), ...(details ? ["details"] : []),
        ...(query === undefined ? [] : ["query"])) &&
        (query === undefined || (details && !requests && messageText(query, 128))) &&
        (after === null || (validKey(after, caller) && (query === undefined || after.startsWith("group:"))))) {
      return { operation, after, requests, details, ...(query === undefined ? {} : {query}) };
    }
    return invalid();
  }

  const selector = Object.hasOwn(fields, "group") ? "group" : "peer";
  const target = selector === "group" ? fields.group : account(fields.peer, "user:");
  if (typeof target !== "string") invalid();
  const key = `${selector}:${target}`;
  if (!validKey(key, caller)) invalid();
  if (operation === "conversation_remove" && exact(fields, "operation", selector)) {
    return { operation, key };
  }
  if (operation === "conversation_add" && exact(fields, "operation", selector)) {
    return {operation: "conversation_save",key,pinned:undefined,muted:undefined};
  }
  if (operation === "conversation_save") {
    if ((pinned !== undefined && typeof pinned !== "boolean") ||
        (muted !== undefined && typeof muted !== "boolean")) invalid();
    const keys = ["operation", selector];
    if (pinned !== undefined) keys.push("pinned");
    if (muted !== undefined) keys.push("muted");
    if (keys.length > 2 && exact(fields, ...keys)) {
      return { operation, key, pinned, muted };
    }
  }
  return invalid();
}

function entries(value: string | null, caller: string): Entry[] {
  if (value === null) return [];
  const parsed = parseJsonValue(value);
  if (!Array.isArray(parsed) || parsed.length > MAX_CONVERSATIONS) invalid();
  let previous = "";
  return parsed.map(item => {
    const entry = object(item);
    const { key, pinned, muted } = entry;
    if (!exact(entry, "key", "pinned", "muted") || !validKey(key, caller) || key <= previous ||
        typeof pinned !== "boolean" || typeof muted !== "boolean") invalid();
    previous = key;
    return { key, pinned, muted };
  });
}

export function validateSavedConversations(value: string, owner: string): void {
  entries(value, owner);
}

function project(entry: Entry) {
  return entry.key.startsWith("group:")
    ? { ...entry, group: entry.key.slice(6) }
    : { ...entry, peer: `user:${entry.key.slice(5)}` };
}

function detailedPage(projection: NonNullable<DataInput["projection"]>, caller: string, query?: string) {
  const page = object(parseJsonValue(projection.context));
  const { entries, incoming, nextAfter } = page;
  if (!Array.isArray(entries) || projection.values.length < 1 || projection.values.length > entries.length ||
      entries.length > PAGE_SIZE || !(nextAfter === null || validKey(nextAfter, caller))) invalid();
  const rows: Fields[] = [];
  const result = { entries: rows, nextAfter,
    ...(typeof incoming === "number" ? { incoming } : {}) };
  // Cursor keys are ASCII. Other fields contribute the same bytes on every
  // iteration. Count each serialized row and the comma between rows once.
  const cursorBytes = (value: string | null) => value === null ? "null".length : value.length + 2;
  const headerBytes = utf8Bytes(JSON.stringify(result)) - cursorBytes(nextAfter);
  let rowBytes = 0;
  const match = query === undefined ? undefined : normalizeForMatch(query).trim();
  for (const [index, value] of projection.values.entries()) {
    const entry = object(entries[index]);
    const key = entry.key;
    if (!validKey(key, caller)) invalid();
    const summary = key.startsWith("group:") ? groupSummary(value, caller) : privateSummary(value, caller, key.slice(5));
    const cursor = index + 1 < entries.length ? key : nextAfter;
    const name = summary && "name" in summary && typeof summary.name === "string"
      ? summary.name : "";
    if (summary === null || (match !== undefined &&
        (!match || !name || !(key.slice(6).includes(match) || normalizeForMatch(name).includes(match))))) {
      result.nextAfter = cursor;
      continue;
    }
    const row = match === undefined ? { ...entry, ...summary } : { key, name };
    const addedBytes = utf8Bytes(JSON.stringify(row)) + (rows.length === 0 ? 0 : 1);
    if (headerBytes + cursorBytes(cursor) + rowBytes + addedBytes > 2048) break;
    rows.push(row);
    rowBytes += addedBytes;
    result.nextAfter = cursor;
  }
  return reply(result);
}

export function savedConversations(
  fields: Fields, caller: string, record: DataInput["record"], guard: NonNullable<DataInput["guards"]>[number] | undefined, projection: DataInput["projection"],
) {
  const request = command(fields, caller);
  if (projection) {
    if (request.operation !== "conversation_list" || !request.details) invalid();
    return detailedPage(projection, caller, request.query);
  }
  if (record === undefined) {
    return select(`conversations:${caller}`, request.operation === "conversation_list" ? FRIENDS_RECORD : undefined);
  }
  const state = entries(record.value, caller);
  if (request.operation === "conversation_list") {
    if (guard === undefined) invalid();
    const combined = new Map<string, ReturnType<typeof project> & { friendship?: number }>(
      state.map(entry => [entry.key, project(entry)]),
    );
    const { peers, incoming } = friendshipDirectory(guard.value, caller);
    for (const [peer, friendship] of peers) {
      const key = `peer:${peer}`;
      const entry = combined.get(key) ?? { key, peer: `user:${peer}`, pinned: false, muted: false };
      combined.set(key, { ...entry, friendship });
    }
    const after = request.after;
    const keys = [...combined.keys()].filter(key => (after === null || key > after) &&
      (request.query === undefined || key.startsWith("group:"))).sort();
    const page = keys.slice(0, request.query === undefined ? PAGE_SIZE : 5);
    if (request.details && page.length) {
      const entries = page.map(key => {
        const { pinned, muted, friendship } = combined.get(key)!;
        return { key, pinned, muted, ...(friendship === undefined ? {} : { friendship }) };
      });
      return { dataVersion: 1 as const,
        records: page.map(key => key.startsWith("group:") ? key : pair(caller, key.slice(5)).join("")),
        context: JSON.stringify({ entries, ...(request.requests ? { incoming } : {}),
          nextAfter: keys.length > page.length ? page.at(-1) : null }) };
    }
    return reply({
      ...(request.requests ? { incoming } : {}),
      entries: page.map(key => combined.get(key)!),
      nextAfter: keys.length > page.length ? page.at(-1) ?? null : null,
    });
  }

  const { key } = request;
  const index = state.findIndex(entry => entry.key >= key);
  const candidate = state[index];
  const existing = candidate?.key === key ? candidate : undefined;
  if (request.operation === "conversation_remove") {
    if (existing === undefined) return reply({ status: "removed" });
    state.splice(index, 1);
    return reply({ status: "removed" }, state);
  }

  const entry = {
    key,
    pinned: request.pinned ?? existing?.pinned ?? false,
    muted: request.muted ?? existing?.muted ?? false,
  };
  const saved = { status: "saved", entry: project(entry) };
  if (existing !== undefined) {
    if (existing.pinned === entry.pinned && existing.muted === entry.muted) return reply(saved);
    state[index] = entry;
  } else {
    if (state.length === MAX_CONVERSATIONS) return reply({ status: "full" });
    state.splice(index === -1 ? state.length : index, 0, entry);
  }
  return reply(saved, state);
}
