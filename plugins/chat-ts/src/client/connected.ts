import { languageAlternatives, parseJsonValue, utf8Bytes, type WidgetInput, type WidgetListItem, type WidgetSnapshot, type WidgetView, type JsonValue }
  from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { ATTACHMENT_MESSAGE, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENT_COUNT, parseAttachmentReference, formatsFromMask, type AttachmentFormat } from "../shared/attachments.js";
import { attachmentAction, readAttachment, sendAttachment, type AttachmentUpload } from "./attachments.js";

import { accountName } from "./account-name.js";
import { mentionHighlights } from "../shared/mentions.js";
import { messageExcerpt } from "../shared/message-excerpt.js";
import { MAX_TEXT_BYTES } from "../shared/limits.js";
import { groupAction, groupDetails, groupView, returnToChat, type GroupMessages, type GroupPanel } from "./group-details.js";
import { closeSearch, previewSearch, searchPage, searchView, selectMatch, startSearch, submitSearch, type SearchMessages, type SearchState } from "./history-search.js";

declare const EKDYS_PREVIEW: boolean;

export type ConnectionMessages = SearchMessages & GroupMessages & Record<
  "title" | "navigationLabel" | "emptyDirectory" | "chooseConversation" |
  "retract" | "markRead" | "retractExpired" | "pin" | "removeFriend" | "createGroup" | "deletedAccount" |
  "addContacts" | "requests" | "emptyConversation" | "requestFailed" | "withdrawnPreview" |
  "nextDirectory" | "olderMessages" | "newerMessages" | "latestMessages" | "sentOutsideHistory" |
  "sendAttachment" | "imageMessage" | "conversationOptions" | "muteConversation" | "confirmRemoveFriend" | "newMessages" | "conversationLimit" | "writeMessage",
  string
>;

type Preferences = { pinned: boolean; muted: boolean };
type Entry = Preferences & {
  key: string; friendship?: number; name?: string; lastMessageAt?: number;
  lastMessageSequence?: number; lastMessagePreview?: string | null; unreadCount?: number;
};
type ChatItem = WidgetListItem & { attachmentSlot?: number; senderDeleted?: true; quoteAuthorDeleted?: true };
type State = {
  entries: Entry[];
  incoming: number;
  unreadBefore?: number;
  nextAfter: string | null;
  selected: string | null;
  nextBefore: number | null;
  nextNewer: number | null;
  messages: ChatItem[];
  formats?: AttachmentFormat[];
  attachmentLimit?: number;
  attachmentCount?: number;
  attachmentUpload?: AttachmentUpload;
  search?: SearchState;
  options?: "menu" | "removeFriend";
  groupPanel?: GroupPanel;
  members?: {id: string; name: string}[];
  readThrough?: number;
  syncDirectory?: true;
};

export function resumableConversation(state: JsonValue): JsonValue {
  const current = state as State | null;
  if (!current || (current.selected !== null && typeof current.selected !== "string") ||
      current.options || current.search || current.groupPanel) return null;
  const { attachmentUpload: _upload, ...conversation } = current;
  return conversation;
}

const conversationAction = "conversation";
const nextPage = "next-page";
const older = "older-messages";
const newer = "newer-messages";
const latest = "latest-messages";
const optionsAction = "conversation-options";
const toggleMute = "toggle-conversation-mute";
const togglePin = "toggle-conversation-pin";
const removeFriendAction = "remove-friend";
const confirmRemoval = "confirm-remove-friend";
const notifyMessages = "notify-new-messages";
const send = "send-message";
export const syncConversation = "sync-active-view";
const maxMessages = 12;
const emptyHistory = { selected: null, nextBefore: null, nextNewer: null, messages: [] };

function fail(): never {
  throw new Error("invalid_chat_account_projection");
}

function fields(value: JsonValue | undefined): Record<string, JsonValue> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) fail();
  return value;
}

function text(value: JsonValue | undefined): string {
  if (typeof value !== "string") fail();
  return value;
}

function number(value: JsonValue | undefined): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) fail();
  return value;
}

function sequenceOf(item: WidgetListItem): number {
  return Number(item.id.slice(1));
}

function messageTime(sentAt: number | undefined) {
  return sentAt === undefined ? {} : { time: new Date(sentAt).toISOString().slice(11, 16) + " UTC" };
}

function withLatestMessage(
  entry: Entry, sequence: number, sentAt: number | undefined, body: string | null,
): Entry {
  if (sequence < (entry.lastMessageSequence ?? 0) ||
      (sentAt !== undefined && sentAt < (entry.lastMessageAt ?? 0))) return entry;
  return { ...entry, lastMessageSequence: sequence,
    ...(sentAt === undefined ? {} : { lastMessageAt: sentAt }),
    lastMessagePreview: body === null ? null : messageExcerpt(body),
  };
}

function key(value: JsonValue | undefined) {
  const raw = text(value);
  if (!/^(?:group|peer):[a-f0-9]{32}$/u.test(raw)) fail();
  return raw;
}

function preferences(item: Record<string, JsonValue>): Preferences {
  const { pinned, muted } = item;
  if (typeof pinned !== "boolean" || typeof muted !== "boolean") fail();
  return { pinned, muted };
}

function preferenceChange(action: string | undefined, raw: string | undefined): Partial<Preferences> | undefined {
  if (raw !== "true" && raw !== "false") return;
  const enabled = raw === "true";
  switch (action) {
    case togglePin: return { pinned: enabled };
    case toggleMute: return { muted: enabled };
  }
}

function unreadForBadge(entry: Entry): number {
  return entry.muted ? 0 : entry.unreadCount ?? 0;
}

function shouldNotify(input: WidgetInput, before: State, entries: Entry[]): boolean {
  if (!input.granted.includes("client.notification.show")) return false;
  const newestKnownTime = Math.max(0, ...before.entries.map(entry => entry.lastMessageAt ?? 0));
  return entries.some(entry => {
    if (unreadForBadge(entry) === 0 || !entry.lastMessageSequence) return false;
    const previous = before.entries.find(candidate => candidate.key === entry.key);
    if (previous) return unreadForBadge(entry) > (previous.unreadCount ?? 0) &&
      entry.lastMessageSequence > (previous.lastMessageSequence ?? 0);
    return before.unreadBefore === undefined && (entry.lastMessageAt ?? 0) > newestKnownTime;
  });
}

function unreadTotal(state: State): number {
  return state.entries.reduce((total, entry) => total + unreadForBadge(entry), state.unreadBefore ?? 0);
}

export function navigationCount(state: JsonValue): number {
  if (state === null || typeof state !== "object" || Array.isArray(state)) return 0;
  const conversation = ("dialogReturn" in state ? state.dialogReturn : state) as State | null;
  if (!conversation || !(conversation.selected === null || typeof conversation.selected === "string")) return 0;
  return Math.min(999999, unreadTotal(conversation) + conversation.incoming);
}

function selectorFor(entry: Entry) {
  return entry.key.startsWith("group:") ? { group: entry.key.slice(6) } : { peer: "user:" + entry.key.slice(5) };
}

function itemId(value: string) {
  const separator = value.indexOf(":");
  const prefix = value.slice(0, 1);
  return prefix + BigInt("0x" + value.slice(separator + 1)).toString(36);
}

function sender(value: JsonValue | undefined): string {
  const raw = text(value);
  if (!/^user:[a-f0-9]{32}$/u.test(raw)) fail();
  return raw.slice(5);
}

function directory(raw: Record<string, JsonValue>): State {
  if (!Array.isArray(raw.entries) || raw.entries.length > 8) fail();
  const entries = raw.entries.map((value): Entry => {
    const item = fields(value);
    const id = key(item.key);
    return { key: id, ...preferences(item),
      ...(id.startsWith("peer:") ? { name: accountName(raw, id.slice(5)) } :
        item.name === undefined ? {} : { name: text(item.name) }),
      ...(item.lastMessageAt === undefined ? {} : { lastMessageAt: number(item.lastMessageAt) }),
      ...(item.lastMessageSequence === undefined ? {} : { lastMessageSequence: number(item.lastMessageSequence) }),
      ...(item.lastMessagePreview === undefined ? {} : {
        lastMessagePreview: item.lastMessagePreview === null ? null : text(item.lastMessagePreview),
      }),
      ...(item.unreadCount === undefined ? {} : { unreadCount: number(item.unreadCount) }),
      ...(item.friendship === undefined ? {} : { friendship: number(item.friendship) }) };
  });
  return {
    entries, incoming: number(raw.incoming), nextAfter: raw.nextAfter === null ? null : key(raw.nextAfter),
    ...emptyHistory,
  };
}

function boundedMessages(messages: ChatItem[], keepOldest: boolean): ChatItem[] {
  const retained: ChatItem[] = [];
  const order = keepOldest ? messages : [...messages].reverse();
  let bytes = 0;
  for (const item of order) {
    // Reserve view space for localized labels, actions and conversation rows.
    bytes += utf8Bytes(JSON.stringify(item)) + 180;
    if (bytes > 9500 || retained.length === maxMessages) break;
    retained.push(item);
  }
  return keepOldest ? retained : retained.reverse();
}

function window(
  state: State, selected: Entry, raw: Record<string, JsonValue>, caller: string,
  keepHistory: boolean, deletedAccount: string,
): State {
  if (!Array.isArray(raw.messages) || raw.messages.length > 2) fail();
  const deleted = (id: string) => Array.isArray(raw.deletedAccountIds) && raw.deletedAccountIds.includes("user:" + id);
  const messages = raw.messages.map((value): ChatItem => {
    const item = fields(value);
    const author = sender(item.sender);
    const senderDeleted = deleted(author);
    const sequence = number(item.sequence);
    if (sequence === 0) fail();
    const message = {
      id: "m" + sequence,
      side: author === caller ? "outgoing" as const : "incoming" as const,
      sender: senderDeleted ? deletedAccount : accountName(raw, author),
      senderId: "user:" + author,
      ...(senderDeleted ? { senderDeleted: true as const } : {}),
      ...messageTime(item.sentAt === undefined ? undefined : number(item.sentAt)),
    };
    if (item.text === null) return { ...message, text: null };
    const body = text(item.text);
    if (item.attachment !== undefined) {
      const attachment = parseAttachmentReference(item.attachment);
      if (!attachment) fail();
      return { ...message, text: ATTACHMENT_MESSAGE, attachmentSlot: attachment.batchSlot ?? attachment.slot,
        attachmentBytes: attachment.bytes, attachmentSha256: attachment.sha256,
        ...(attachment.name === undefined ? {} : { attachmentName: attachment.name }) };
    }
    const highlights = highlightMentions(selected.key, body);
    if (item.reference === undefined) return { ...message, ...highlights, text: body };
    const reference = fields(item.reference);
    const quoted = sender(reference.sender);
    const quoteAuthorDeleted = deleted(quoted);
    return { ...message, ...highlights, text: body, ...(quoteAuthorDeleted ? { quoteAuthorDeleted: true } : {}), quote: {
      id: "m" + number(reference.sequence),
      author: quoteAuthorDeleted ? deletedAccount : accountName(raw, quoted),
      ...(reference.text === undefined ? {} : { text: text(reference.text) }),
    } };
  });
  const newest = raw.messages.at(-1);
  const sentAt = newest === undefined ? undefined : fields(newest).sentAt;
  const first = messages[0];
  const last = messages.at(-1);
  const latestSequence = raw.latestSequence === null ? 0 : number(raw.latestSequence);
  const nextBefore = raw.nextBefore === null ? null : number(raw.nextBefore);
  const nextAfter = raw.nextAfter === null ? null : number(raw.nextAfter);
  const lastSequence = last && sequenceOf(last);
  if ((lastSequence !== undefined && lastSequence > latestSequence) ||
      nextAfter !== (lastSequence !== undefined && lastSequence < latestSequence ? lastSequence : null) ||
      (nextBefore !== null && (!first || sequenceOf(first) !== nextBefore)) ||
      (first && lastSequence !== sequenceOf(first) + messages.length - 1)) fail();

  // An older page can extend the current window only when it joins the
  // retained range. Forward pages are fresh server snapshots.
  const retained = state.messages[0];
  const retainedEnd = state.messages.at(-1);
  const visible = keepHistory && lastSequence !== undefined && retained && retainedEnd &&
      lastSequence + 1 === sequenceOf(retained) && sequenceOf(retainedEnd) <= latestSequence
    ? boundedMessages([...messages, ...state.messages], true)
    : messages;
  const end = visible.at(-1);
  const nextNewer = end && sequenceOf(end) < latestSequence ? sequenceOf(end) : null;
  const entry = {
    ...(last && lastSequence === latestSequence
      ? withLatestMessage(selected, lastSequence!, sentAt === undefined ? undefined : number(sentAt), last.text)
      : selected),
    ...(raw.name === undefined ? {} : { name: text(raw.name) }),
    unreadCount: number(raw.unreadCount),
  };
  const formats = formatsFromMask(raw.formatMask);
  if (formats === null) fail();
  const attachmentLimit = number(raw.maxBytes);
  if (!Number.isInteger(attachmentLimit) || attachmentLimit < 1 || attachmentLimit > MAX_ATTACHMENT_BYTES) fail();
  const attachmentCount = number(raw.maxCount);
  if (!Number.isInteger(attachmentCount) || attachmentCount < 1 || attachmentCount > MAX_ATTACHMENT_COUNT) fail();
  const members = raw.members;
  if (selected.key.startsWith("group:") && (!Array.isArray(members) || members.length > 15 ||
      members.some(id => typeof id !== "string" || !/^[0-9a-f]{32}$/u.test(id)))) fail();
  return {
    ...state, selected: entry.key, formats, attachmentLimit, attachmentCount, members: Array.isArray(members)
      ? members.map(value => {
        const id = text(value);
        return {id, name: accountName(raw, id)};
      }) : [],
    entries: state.entries.map(previous => previous.key === entry.key ? entry : previous),
    nextBefore, nextNewer,
    readThrough: number(raw.readThrough),
    messages: visible,
  };
}

export function connected(
  input: WidgetInput, fallback: string, catalogs: Record<string, ConnectionMessages>,
): WidgetSnapshot | { accountRequest: string } | { attachmentPart: string } | { attachmentStaged: true } | { actionRejected: true | "file_transfer_too_large" } {
  if (input.account === undefined) fail();
  const caller = sender(input.account.id);
  let state = input.state as State | null;
  const action = input.event?.action;
  const removeFriend = action === confirmRemoval;
  const target = action === conversationAction
    ? state?.entries.find(entry => itemId(entry.key) === input.event?.value)
    : state?.entries.find(entry => entry.key === state?.selected);
  const followQuote = action === "locate-quote";
  const itemAction = action === "retract" || action === "mark-read";
  const item = itemAction || followQuote ? state?.messages.find(message => message.id === input.event?.value) : undefined;
  const sequence = item === undefined ? undefined : sequenceOf(item);
  const syncing = action === syncConversation;
  const syncDirectory = syncing && (!target || state?.syncDirectory || state?.nextNewer != null);
  const listing = action === undefined || action === nextPage || syncDirectory;
  const result = input.accountResult;
  const rejected = { actionRejected: true as const };
  if (action === notifyMessages) {
    return state && input.event?.deviceResult
      ? conversationView(state, fallback, catalogs)
      : rejected;
  }
  if (action === sendAttachment || action === readAttachment) {
    if (!state || !target || state.options || state.search || state.groupPanel) return rejected;
    const attachment = attachmentAction(input, selectorFor(target), target.key, state.attachmentUpload, id => {
      const item = state!.messages.find(message => message.id === id);
      return item?.attachmentBytes !== undefined && item.attachmentSlot !== undefined
        ? { slot: item.attachmentSlot, bytes: item.attachmentBytes } : undefined;
    });
    if (attachment === null) return rejected;
    if ("actionRejected" in attachment && attachment.actionRejected) return { actionRejected: attachment.actionRejected };
    if ("accountRequest" in attachment) return attachment;
    if (attachment.attachmentPart !== undefined) return { attachmentPart: attachment.attachmentPart };
    if (attachment.upload !== undefined && attachment.upload === state.attachmentUpload) return { attachmentStaged: true };
    const { attachmentUpload: _previous, ...current } = state;
    if (attachment.sent !== undefined) {
      let next = current;
      for (const receipt of attachment.sent) {
        next = appendSent(next, { ...receipt, accountNames: attachment.names ?? null }, { action: sendAttachment, value: ATTACHMENT_MESSAGE }, caller);
      }
      return conversationView(next, fallback, catalogs);
    }
    return conversationView(attachment.upload === undefined ? current : { ...current, attachmentUpload: attachment.upload }, fallback, catalogs);
  }
  const change = preferenceChange(action, input.event?.value);
  if (action === optionsAction) {
    if (!state || !target || result || state.search || state.groupPanel || state.options) return rejected;
    return optionsView({ ...state, options: "menu" }, target, fallback, catalogs);
  }
  if (state?.options) {
    if (!target) return rejected;
    const { options, ...conversation } = state;
    if (action === returnToChat) {
      return options === "removeFriend" ? optionsView({ ...conversation, options: "menu" }, target, fallback, catalogs) :
        conversationView(conversation, fallback, catalogs);
    }
    if (action === removeFriendAction && target.friendship !== undefined && options === "menu" && !result) {
      return optionsView({ ...state, options: "removeFriend" }, target, fallback, catalogs);
    }
    if (options === "removeFriend" ? removeFriend : action === startSearch || action === groupDetails) {
      state = conversation;
    } else if (options !== "menu" || change === undefined) {
      return rejected;
    }
  } else if (action === toggleMute || action === togglePin || action === removeFriendAction || removeFriend ||
             action === startSearch || action === groupDetails ||
             action === latest && state?.nextNewer == null) {
    return rejected;
  }
  if (state && target?.key.startsWith("group:") && (state.groupPanel || action === groupDetails)) {
    const { groupPanel, ...conversation } = state;
    if (action === returnToChat) return conversationView(conversation, fallback, catalogs);
    const group = target.key.slice(6);
    const nextPanel = groupAction(input, group, caller, groupPanel);
    if ("accountRequest" in nextPanel || "actionRejected" in nextPanel) return nextPanel;
    if ("exited" in nextPanel) {
      const { members: _members, readThrough: _readThrough, ...remaining } = conversation;
      return conversationView({
        ...remaining, ...emptyHistory,
        entries: remaining.entries.filter(entry => entry.key !== target.key),
      }, fallback, catalogs);
    }
    const entries = target.name === nextPanel.details.name ? conversation.entries : conversation.entries.map(entry =>
      entry.key === target.key ? { ...entry, name: nextPanel.details.name } : entry);
    const members = groupPanel?.details.members === nextPanel.details.members ? conversation.members :
      nextPanel.details.members.filter(member => member.id !== caller)
        .map(({ id, name }) => ({ id, name }));
    const next = { ...conversation, groupPanel: nextPanel, entries, ...(members ? { members } : {}) };
    return { widgetVersion: 1, state: next, view: groupView(nextPanel, group, caller, fallback, catalogs) };
  }
  const search = state?.search;
  const selectedMatch = action === selectMatch ? search?.matches.find(match => "m" + match.sequence === input.event?.value) : undefined;
  if (action === startSearch || action === submitSearch || action === selectMatch && !selectedMatch) {
    if (!target || !state) return rejected;
    const more = action === selectMatch && input.event?.value === "more";
    if (action === selectMatch && !more) return rejected;
    const query = more ? search?.query : input.event?.value;
    let page: SearchState;
    if (action === startSearch) {
      page = searchPage("");
    } else {
      if (!search || !query || more && search.before === null) return rejected;
      if (!result) return { accountRequest: JSON.stringify({ operation: "search",
        ...selectorFor(target), query, before: more ? search.before : null }) };
      if (!("value" in result)) return rejected;
      page = searchPage(query, fields(parseJsonValue(result.value)));
    }
    return { widgetVersion: 1, state: { ...state, search: page }, view: searchView(page, fallback, catalogs) };
  }
  if (result === undefined) {
    if (syncing && (state?.search || state?.options)) return rejected;
    if (listing) {
      const after = action === nextPage ? state?.nextAfter : null;
      if (after === undefined) fail();
      return { accountRequest: JSON.stringify({ operation: "conversation_list", after, requests: true, details: true }) };
    }
    if (action === undefined || target === undefined || !removeFriend && !change && !itemAction && !followQuote &&
        ![conversationAction, older, newer, latest, send, selectMatch, closeSearch, syncConversation].includes(action)) fail();
    const group = target.key.startsWith("group:");
    const selector = selectorFor(target);
    if (followQuote) {
      const reference = item?.quote?.id;
      if (!reference || !/^m[1-9][0-9]*$/u.test(reference)) return rejected;
      return { accountRequest: JSON.stringify({ operation: "conversation_window", ...selector, around: Number(reference.slice(1)) }) };
    }
    if (selectedMatch) return { accountRequest: JSON.stringify({ operation: "conversation_window", ...selector, around: selectedMatch.sequence }) };
    if (removeFriend) {
      if (group || target.friendship === undefined) return rejected;
      return { accountRequest: JSON.stringify({ operation: "friend_remove", ...selector, friendship: target.friendship }) };
    }
    if (change) {
      return { accountRequest: JSON.stringify({ operation: "conversation_save", ...selector, ...change }) };
    }
    if (itemAction) {
      if (item?.text == null || sequence === undefined || !Number.isSafeInteger(sequence) || sequence < 1 ||
          (action === "retract" ? item.side !== "outgoing" : item.side !== "incoming" || sequence <= (state?.readThrough ?? 0))) {
        return { actionRejected: true };
      }
      return { accountRequest: JSON.stringify(action === "retract"
        ? { operation: "retract", ...selector, sequence }
        : { operation: "mark_read", ...selector, through: sequence }) };
    }
    if (action === send) {
      const event = input.event;
      if (event?.value === undefined || utf8Bytes(event.value) > MAX_TEXT_BYTES ||
          !/^[a-f0-9]{32}$/u.test(input.account.requestId)) fail();
      const quote = event.quote;
      if (quote !== undefined && !state?.messages.some(message => message.id === quote.id && message.text !== null &&
          (quote.range === undefined || message.attachmentBytes === undefined))) return rejected;
      return { accountRequest: JSON.stringify({
        operation: "send", ...selector, token: input.account.requestId, text: event.value,
        ...(quote === undefined ? {} : { replyTo: Number(quote.id.slice(1)), ...(quote.range === undefined ? {} : { quote: quote.range }) }),
      }) };
    }
    if ((action === older && state?.nextBefore == null) ||
        (action === newer && state?.nextNewer == null)) return rejected;
    const request = action === conversationAction && !group
      ? { operation: "open", ...selector, acknowledge: true }
      : { operation: "conversation_window", ...selector,
        ...(action === newer ? { after: state?.nextNewer } : { before: action === older ? state?.nextBefore : null }),
        ...(action === latest || action === conversationAction ? { acknowledge: true } : {}) };
    return { accountRequest: JSON.stringify(request) };
  }

  if ((selectedMatch || followQuote || action === closeSearch) && !("value" in result)) return rejected;
  const projection = "value" in result ? fields(parseJsonValue(result.value)) : null;
  if (syncing && state && projection === null) {
    if (!target || syncDirectory) return rejected;
    const { members: _members, ...current } = state;
    return conversationView({ ...current, ...emptyHistory,
      entries: current.entries.filter(entry => entry.key !== target.key) }, fallback, catalogs);
  }
  if (syncing && syncDirectory && state && projection) {
    const update = directory(projection);
    const { syncDirectory: _synced, ...current } = state;
    // Preserve the reader's current page and a selected conversation beyond
    // the first page. Only merge rows returned by the current directory read.
    if (current.unreadBefore !== undefined || current.selected != null &&
        !update.entries.some(entry => entry.key === current.selected)) {
      const entries = current.entries.map(entry => update.entries.find(fresh => fresh.key === entry.key) ?? entry);
      return conversationView({ ...current, incoming: update.incoming, entries },
        fallback, catalogs, undefined, shouldNotify(input, state, entries));
    }
    return conversationView({ ...current, entries: update.entries,
      incoming: update.incoming, nextAfter: update.nextAfter,
    }, fallback, catalogs, undefined, shouldNotify(input, state, update.entries));
  }
  if (syncing && state && target && projection) {
    const updated = window(state, target, projection, caller, false, catalogs[fallback]!.deletedAccount);
    const first = updated.messages[0], fresh = updated.messages.at(-1);
    const previous = state.messages.filter(item =>
      first && fresh && sequenceOf(item) < sequenceOf(first));
    // Keep already loaded history contiguous. The fresh tail can contain a retraction.
    if (first && previous.length && sequenceOf(previous.at(-1)!) + 1 === sequenceOf(first)) {
      updated.messages = boundedMessages([...previous, ...updated.messages], false);
      if (updated.messages[0]?.id !== first.id) {
        updated.nextBefore = updated.messages[0]?.id === state.messages[0]?.id
          ? state.nextBefore : sequenceOf(updated.messages[0]!);
      }
    }
    return conversationView({ ...updated, syncDirectory: true }, fallback, catalogs, undefined,
      shouldNotify(input, state, updated.entries));
  }
  if (action === send && projection?.status !== "sent") return { actionRejected: true };
  if (change && state && target) {
    if (projection?.status === "full") {
      return optionsView(state, target, fallback, catalogs, "conversationLimit");
    }
    if (projection?.status !== "saved") return rejected;
    const saved = fields(projection.entry);
    const confirmed = preferences(saved);
    if (saved.key !== target.key || (change.muted !== undefined && confirmed.muted !== change.muted) ||
        (change.pinned !== undefined && confirmed.pinned !== change.pinned)) return rejected;
    const updated = { ...target, ...confirmed };
    const next = { ...state, entries: state.entries.map(entry => entry.key === target.key ? updated : entry) };
    return optionsView(next, updated, fallback, catalogs);
  }
  if (removeFriend && (!state || !target || projection?.status !== "none")) return rejected;
  const expired = action === "retract" && projection?.status === "retract_expired" && projection.sequence === sequence;
  if (itemAction && (!state || !target || !item || !projection ||
      (action === "retract" && !expired && (projection.status !== "retracted" || projection.sequence !== sequence)) ||
      (action === "mark-read" && number(projection.readThrough) < sequence!))) return { actionRejected: true };
  let next: State;
  if (projection === null) {
    const entries = state?.entries?.map(entry => entry.key === target?.key
      ? { key: entry.key, pinned: entry.pinned, muted: entry.muted,
        ...(entry.friendship === undefined ? {} : { friendship: entry.friendship }) } : entry) ?? [];
    next = { entries, incoming: state?.incoming ?? 0, nextAfter: state?.nextAfter ?? null,
      ...(state?.unreadBefore === undefined ? {} : { unreadBefore: state.unreadBefore }), ...emptyHistory };
  } else if (listing) {
    next = directory(projection);
    if (action === nextPage && state) {
      next.unreadBefore = unreadTotal(state);
    }
    // A dialog close reloads the directory before restoring the visible
    // conversation. A missing or changed head requires opening it again.
    if (action === undefined && state?.selected) {
      const selected = next.entries.find(entry => entry.key === state?.selected);
      const previous = state.entries.find(entry => entry.key === state?.selected);
      if (selected && previous &&
          (selected.key.startsWith("group:") || selected.friendship !== undefined) &&
          selected.friendship === previous.friendship &&
          selected.lastMessageSequence === previous.lastMessageSequence &&
          selected.lastMessagePreview === previous.lastMessagePreview &&
          selected.unreadCount === previous.unreadCount) {
        next = { ...state, entries: next.entries, incoming: next.incoming, nextAfter: next.nextAfter };
      }
    }
  } else {
    if (!state || !target) fail();
    if (removeFriend) next = {
      ...state, entries: state.entries.filter(entry => entry.key !== target.key),
      ...(state.selected === target.key ? emptyHistory : {}),
    };
    else if (action === send) next = appendSent(state, projection, input.event, caller);
    else if (action === "retract" && item) next = expired ? state : withdraw(state, item.id);
    else if (action === "mark-read") {
      next = { ...state, readThrough: number(projection.readThrough), entries: state.entries.map(entry =>
        entry.key === target.key ? { ...entry, unreadCount: number(projection.unreadCount) } : entry) };
    } else next = window(state, target, projection, caller, action === older, catalogs[fallback]!.deletedAccount);
  }
  if (next.search) {
    const { search: _finished, ...conversationState } = next;
    next = conversationState;
  }
  const sentOutsideHistory = action === send &&
    !next.messages.some(message => sequenceOf(message) === projection?.sequence);
  return conversationView(next, fallback, catalogs, expired ? "retractExpired" :
    projection === null ? "requestFailed" : sentOutsideHistory ? "sentOutsideHistory" : undefined);
}

// The preview owns only a synthetic conversation. Use the normal projection
// and rendering functions so a save also refreshes the currently open menu.
export function previewConversation(input: WidgetInput, fallback: string, catalogs: Record<string, ConnectionMessages>) {
  const caller = "a".repeat(32);
  const peer = "b".repeat(32);
  const key = "peer:" + peer;
  const state: State = (input.state as State | null) ?? {
    ...emptyHistory, incoming: 0, nextAfter: null, selected: key,
    entries: [{key, name: "Alex", muted: false, pinned: false}],
    messages: [{id: "m1", side: "incoming", sender: "Alex", senderId: "user:" + peer, text: "Hello!"}],
    readThrough: 1,
  };
  const entry = state.entries[0]!;
  const event = input.event;
  const rejected = { actionRejected: true as const };
  if (!event) {
    if (state.search) return { widgetVersion: 1 as const, state, view: searchView(state.search, fallback, catalogs) };
    return state.options ? optionsView(state, entry, fallback, catalogs) : conversationView(state, fallback, catalogs);
  }
  if (state.search || event.action === startSearch) {
    const { options, search, ...conversation } = state;
    if (event.action === closeSearch || event.action === selectMatch &&
        search?.matches.some(match => "m" + match.sequence === event.value)) {
      return conversationView(conversation, fallback, catalogs);
    }
    let page: SearchState | undefined;
    if (options && event.action === startSearch) page = searchPage("");
    if (search && event.action === submitSearch && event.value) page = previewSearch(state.messages, event.value, null);
    if (search?.before && event.action === selectMatch && event.value === "more") {
      page = previewSearch(state.messages, search.query, search.before);
    }
    if (!page) return rejected;
    return { widgetVersion: 1 as const, state: { ...conversation, search: page }, view: searchView(page, fallback, catalogs) };
  }
  if (event.action === send && event.value?.trim()) {
    const sequence = sequenceOf(state.messages.at(-1)!) + 1;
    const sent = appendSent(state, {sequence}, event, caller);
    return conversationView({...sent, nextBefore: null}, fallback, catalogs);
  }
  const change = preferenceChange(event.action, event.value);
  if (change) {
    const updated = {...entry, ...change};
    return optionsView({...state, entries: [updated]}, updated, fallback, catalogs);
  }
  if (event.action === optionsAction) return optionsView({...state, options: "menu"}, entry, fallback, catalogs);
  if (event.action === returnToChat || event.action === conversationAction) {
    const {options: _options, ...conversation} = state;
    return conversationView(conversation, fallback, catalogs);
  }
  if (event.action === "retract" && event.value &&
      state.messages.some(item => item.id === event.value && item.side === "outgoing" && item.text != null)) {
    return conversationView(withdraw(state, event.value), fallback, catalogs);
  }
  return rejected;
}

function optionsView(
  state: State, target: Entry, fallback: string, catalogs: Record<string, ConnectionMessages>,
  notice?: "conversationLimit",
): WidgetSnapshot {
  const confirmingRemoval = state.options === "removeFriend";
  const actions = (messages: ConnectionMessages): WidgetView["actions"] => [
    { id: returnToChat, label: messages.backToConversation },
    ...(confirmingRemoval ? [
      { id: confirmRemoval, label: messages.removeFriend, destructive: true as const },
    ] : [
      { id: startSearch, label: messages.searchHistory, icon: "search" as const },
      ...(target.key.startsWith("group:") ? [{ id: groupDetails, label: messages.groupDetails }] : []),
      ...(target.friendship === undefined ? [] : [
        { id: removeFriendAction, label: messages.removeFriend, destructive: true as const },
      ]),
    ]),
  ];
  const settings = (messages: ConnectionMessages) => confirmingRemoval ? [] : [
    { id: togglePin, label: messages.pin, enabled: target.pinned },
    { id: toggleMute, label: messages.muteConversation, enabled: target.muted },
  ];
  const message = (messages: ConnectionMessages) =>
    confirmingRemoval ? messages.confirmRemoveFriend : notice ? messages[notice] : "";
  const localize = (messages: ConnectionMessages) => ({
    text: message(messages),
    trayLabel: messages.title,
    navigationLabel: messages.navigationLabel,
    navigationEmptyText: messages.emptyDirectory,
    labels: { "dialog.title": messages.conversationOptions,
      ...Object.fromEntries(actions(messages).map(({ id, label }) => ["action." + id, label])),
      ...Object.fromEntries(settings(messages).map(({ id, label }) => ["setting." + id, label])) },
  });
  const messages = catalogs[fallback]!;
  return {
    widgetVersion: 1,
    state,
    view: {
      text: message(messages),
      trayLabel: messages.title, actions: actions(messages),
      settings: settings(messages),
      dialog: { title: messages.conversationOptions, closeAction: returnToChat, menu: true },
      localizations: languageAlternatives({ fallback, catalogs }, localize),
    },
  };
}

function conversationView(
  next: State, fallback: string, catalogs: Record<string, ConnectionMessages>,
  notice?: "retractExpired" | "requestFailed" | "sentOutsideHistory" | "conversationLimit",
  notification = false,
): WidgetSnapshot {
  const group = next.selected?.startsWith("group:");
  const selected = next.entries.find(entry => entry.key === next.selected);
  const directoryCommands = EKDYS_PREVIEW ? [] : [
    ["create-group", "createGroup", "groupAdd"],
    ["add-contacts", "addContacts", "personAdd"],
    ["requests", "requests", "inbox"],
  ] as const;
  const directoryActions = [...directoryCommands.map(([id]) => id), ...(next.nextAfter === null ? [] : [nextPage])];
  const pins: string[] = [];
  let selectedId: string | null = null;
  const navigationItems = next.entries.map(entry => {
    const id = itemId(entry.key);
    if (entry.key === next.selected) selectedId = id;
    if (entry.pinned) pins.push(id);
    return {
      id, label: entry.name ?? (entry.key.startsWith("peer:") ? accountName(undefined, entry.key.slice(5)) : entry.key.slice(6)),
      ...(entry.key.startsWith("group:") ? { group: true as const } : {}),
      ...(entry.key.startsWith("peer:") ? { accountId: "user:" + entry.key.slice(5) } : {}),
      ...(entry.lastMessagePreview === null
        ? { detail: catalogs[fallback]!.withdrawnPreview }
        : entry.lastMessagePreview ? { detail: entry.lastMessagePreview } : {}),
      ...(entry.lastMessageAt === undefined ? {} : { lastMessageAt: entry.lastMessageAt }),
      ...(entry.unreadCount === undefined ? {} : { unreadCount: entry.unreadCount }),
      ...(entry.muted ? { indicator: { icon: "bellOff" as const, label: catalogs[fallback]!.muteConversation } } : {}),
    };
  });
  const message = notice ?? (next.selected === null ? "chooseConversation" :
    next.messages.length === 0 ? "emptyConversation" : undefined);
  const label = (messages: ConnectionMessages) => ({
    text: message === undefined ? "" : messages[message],
    trayLabel: messages.title,
    navigationLabel: messages.navigationLabel,
    navigationEmptyText: messages.emptyDirectory,
  });
  const historicalLabels = next.messages.flatMap(item => [
    ...(item.senderDeleted ? [`item.${item.id}.sender`] : []),
    ...(item.quoteAuthorDeleted ? [`item.${item.id}.quote-author`] : []),
  ]);
  const localize = (messages: ConnectionMessages) => {
    const labels = {
      "status.requests": messages.requests,
      "indicator.belloff": messages.muteConversation,
      "action.retract": messages.retract,
      "action.mark-read": messages.markRead,
      ...Object.fromEntries(directoryCommands.map(([id,key]) => ["action."+id, messages[key]])),
      ...Object.fromEntries(next.entries.filter(entry => entry.lastMessagePreview === null)
        .map(entry => [`entry.${itemId(entry.key)}.detail`, messages.withdrawnPreview])),
      ...(next.nextAfter === null ? {} : { [`action.${nextPage}`]: messages.nextDirectory }),
      ...(next.nextBefore === null ? {} : { [`action.${older}`]: messages.olderMessages }),
      ...(next.nextNewer === null ? {} : {
        [`action.${newer}`]: messages.newerMessages,
        [`action.${latest}`]: messages.latestMessages,
      }),
      ...(next.selected === null ? {} : { [`action.${optionsAction}`]: messages.conversationOptions }),
      ...(next.selected === null ? {} : { input: messages.writeMessage, "attachments.label": messages.sendAttachment }),
    };
    return { ...label(messages), labels: {
      ...labels,
      ...Object.fromEntries(historicalLabels.slice(0, Math.max(0, 32 - Object.keys(labels).length))
        .map(key => [key, messages.deletedAccount])),
    } };
  };
  const messages = catalogs[fallback]!;
  const defaultText = label(messages);
  return {
    widgetVersion: 1, state: next,
    view: {
      text: defaultText.text,
      trayLabel: defaultText.trayLabel,
      layout: "conversation",
      ...(EKDYS_PREVIEW ? {} : { syncAction: syncConversation, shortcutActions: ["create-group", "requests"] }),
      ...(notification ? { notificationAction: notifyMessages } : {}),
      ...(next.incoming>0 ? {statusItems:[{id:"requests",label:messages.requests,icon:"inbox",count:next.incoming,action:"requests"}]} : {}),
      actions: [
        ...(notification ? [{
          id: notifyMessages, label: messages.newMessages, device: "client.notification.show" as const,
        }] : []),
        ...directoryCommands.map(([id, key, icon]) => ({ id, label: messages[key], icon })),
        ...(next.nextAfter === null ? [] : [{ id: nextPage, label: messages.nextDirectory, icon: "more" as const }]),
        ...(next.nextBefore === null ? [] : [{ id: older, label: messages.olderMessages, icon: "history" as const }]),
        ...(next.nextNewer === null ? [] : [
          { id: newer, label: messages.newerMessages },
          { id: latest, label: messages.latestMessages, icon: "latest" as const },
        ]),
        ...(selected === undefined ? [] : [
          { id: optionsAction, label: messages.conversationOptions, icon: "more" as const },
        ]),
      ],
      items: next.messages.map(({ attachmentSlot: _slot, senderDeleted: _deleted, quoteAuthorDeleted: _quoted, ...item }) => {
        if (item.text === null || item.side === undefined) return item;
        const menuAction = item.side === "outgoing" ? { id: "retract", label: messages.retract } :
          sequenceOf(item) > (next.readThrough ?? 0) ? { id: "mark-read", label: messages.markRead } : undefined;
        return { ...item, canQuote: true as const,
          ...(item.attachmentBytes === undefined ? {} : { text: item.attachmentName ?? messages.imageMessage }),
          ...(menuAction ? { menuAction } : {}), ...(item.quote ? { quoteAction: "locate-quote" } : {}) };
      }),
      ...(next.selected === null || EKDYS_PREVIEW ? {} : {
        attachments: { pageUpload: true, send: sendAttachment, read: readAttachment, label: messages.sendAttachment, maxBytes: next.attachmentLimit ?? MAX_ATTACHMENT_BYTES, maxCount: next.attachmentCount ?? MAX_ATTACHMENT_COUNT, formats: next.formats ?? [] },
      }),
      ...(next.selected === null ? {} : {
        input: { id: send, label: messages.writeMessage, maxBytes: MAX_TEXT_BYTES,
          ...(next.selected.startsWith("group:") && next.members?.length ? { suggestions: next.members.map(({ id, name }) => ({ label: name, value: "@" + id })) } : {}) },
      }),
      navigation: {
        id: conversationAction, label: defaultText.navigationLabel, emptyText: defaultText.navigationEmptyText,
        selected: selectedId, recentFirst: true,
        toolbarActions: directoryActions,
        ...(selected === undefined ? {} : { headerActions: [optionsAction] }),
        ...(pins.length === 0 ? {} : { pinned: pins }),
        items: navigationItems,
      },
      localizations: {
        ...languageAlternatives({ fallback, catalogs }, localize),
        ...(historicalLabels.length === 0 ? {} : {
          [fallback]: { labels: Object.fromEntries(historicalLabels.map(key => [key, messages.deletedAccount])) },
        }),
      },
    },
  };
}

function withdraw(state: State, id: string): State {
  const entries = state.entries.map(entry =>
    entry.key === state.selected && "m" + entry.lastMessageSequence === id
      ? { ...entry, lastMessagePreview: null } : entry);
  return { ...state, entries, messages: state.messages.map(item => {
    if (item.side === undefined || item.text === null) return item;
    if (item.id === id) return { id, side: item.side, sender: item.sender!,
      ...(item.senderId === undefined ? {} : { senderId: item.senderId }), text: null,
      ...(item.time === undefined ? {} : { time: item.time }) };
    if (item.quote?.id === id) return { ...item, quote: { id, author: item.quote.author } };
    return item;
  }) };
}

function appendSent(
  state: State, receipt: Record<string, JsonValue>, event: WidgetInput["event"], caller: string,
): State {
  if (event?.value === undefined || state.selected === null) fail();
  const body = receipt.text === undefined ? event.value : receipt.text;
  if (typeof body !== "string" || !body.trim() || utf8Bytes(body) > MAX_TEXT_BYTES) fail();
  const sequence = number(receipt.sequence);
  if (sequence === 0) fail();
  const id = "m" + sequence;
  const sentAt = receipt.sentAt === undefined ? undefined : number(receipt.sentAt);
  const entries = state.entries.map(entry =>
    entry.key === state.selected ? withLatestMessage(entry, sequence, sentAt, body) : entry);
  const first = state.messages[0];
  const last = state.messages.at(-1);
  if (first && sequence < sequenceOf(first)) return { ...state, entries };
  if (last && sequence > sequenceOf(last) &&
      (state.nextNewer !== null || sequence > sequenceOf(last) + 1)) {
    // Keep the history window intact. The confirmed message is reachable
    // without skipping messages between that window and the new receipt.
    return { ...state, entries, nextNewer: sequenceOf(last) };
  }
  const selection = event.quote;
  const original = state.messages.find(message => message.id === selection?.id);
  if (selection !== undefined && (original?.text == null || original.sender === undefined)) fail();
  const attachment = receipt.attachment === undefined ? undefined : parseAttachmentReference(receipt.attachment);
  if (attachment === null) fail();
  const item: ChatItem = {
    id, text: body, side: "outgoing", sender: accountName(receipt, caller),
    senderId: "user:" + caller, ...messageTime(sentAt),
    ...(attachment === undefined ? highlightMentions(state.selected, body) : {
      attachmentBytes: attachment.bytes, attachmentSlot: attachment.batchSlot ?? attachment.slot, attachmentSha256: attachment.sha256,
      ...(attachment.name === undefined ? {} : { attachmentName: attachment.name }),
    }),
  };
  if (original?.text != null && original.sender !== undefined && selection !== undefined) {
    const range = selection.range;
    item.quote = { id: original.id, author: original.sender };
    if (original.attachmentBytes !== undefined) item.quote.text = original.attachmentName ?? ATTACHMENT_MESSAGE;
    else if (range !== undefined) item.quote.text = Array.from(original.text).slice(range.start, range.end).join("");
  }
  const messages = state.messages.filter(message => message.id !== id);
  const after = messages.findIndex(message => sequenceOf(message) > sequence);
  messages.splice(after === -1 ? messages.length : after, 0, item);
  const visible = boundedMessages(messages, false);
  return {
    ...state, entries, messages: visible,
    nextBefore: visible.length < messages.length ? sequenceOf(visible[0]!) : state.nextBefore,
  };
}

function highlightMentions(conversation: string, body: string) {
  if (!conversation.startsWith("group:")) return {};
  const highlights = mentionHighlights(body);
  return highlights.length === 0 ? {} : { highlights };
}
