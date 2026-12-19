import { i18n } from "./i18n/messages.js";
import { parseJsonValue, utf8Bytes, type WidgetInput, type WidgetSnapshot, type JsonValue }
  from "@ekdys/plugin-sdk";
import { ATTACHMENT_MESSAGE, MAX_ATTACHMENT_COUNT, parseAttachmentReference, formatsFromMask } from "../shared/attachments.js";
import { attachmentAction, readAttachment, sendAttachment } from "./attachments.js";

import { type Preferences, type Entry, type ChatItem, type State,
  conversationAction, nextPage, older, newer, latest, optionsAction, toggleMute, togglePin,
  removeFriendAction, confirmRemoval, notifyMessages, send, syncConversation, sequenceOf, itemId,
} from "./conversation.js";
import { conversationView, optionsView } from "./conversation-view.js";
import { accountName } from "./account-name.js";
import { mentionHighlights } from "../shared/mentions.js";
import { messageExcerpt } from "../shared/message-excerpt.js";
import { DIRECTORY_PAGE_SIZE, MAX_GROUP_MEMBERS, MAX_TEXT_BYTES, MESSAGE_PAGE_SIZE } from "../shared/limits.js";
import { groupAction, groupDetails, groupView, returnToChat } from "./group-details.js";
import { closeSearch, searchPage, searchView, selectMatch, startSearch, submitSearch, type SearchState } from "./history-search.js";

export function resumableConversation(state: JsonValue): JsonValue {
  const current = state as State | null;
  if (!current || (current.selected !== null && typeof current.selected !== "string") ||
      current.options || current.search || current.groupPanel) return null;
  const { attachmentUpload: _upload, ...conversation } = current;
  return conversation;
}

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

export function preferenceChange(action: string | undefined, raw: string | undefined): Partial<Preferences> | undefined {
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

function sender(value: JsonValue | undefined): string {
  const raw = text(value);
  if (!/^user:[a-f0-9]{32}$/u.test(raw)) fail();
  return raw.slice(5);
}

function directory(raw: Record<string, JsonValue>): State {
  if (!Array.isArray(raw.entries) || raw.entries.length > DIRECTORY_PAGE_SIZE) fail();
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

function window(
  state: State, selected: Entry, raw: Record<string, JsonValue>, caller: string,
  keepHistory: boolean, deletedAccount: string,
): State {
  if (!Array.isArray(raw.messages) || raw.messages.length > MESSAGE_PAGE_SIZE) fail();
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
    ? [...messages, ...state.messages]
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
  const attachmentLimit = raw.maxBytes === null ? null : number(raw.maxBytes);
  if (attachmentLimit !== null && (!Number.isSafeInteger(attachmentLimit) || attachmentLimit < 1)) fail();
  const attachmentCount = number(raw.maxCount);
  if (!Number.isInteger(attachmentCount) || attachmentCount < 1 || attachmentCount > MAX_ATTACHMENT_COUNT) fail();
  const members = raw.members;
  if (selected.key.startsWith("group:") && (!Array.isArray(members) || members.length >= MAX_GROUP_MEMBERS ||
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
  input: WidgetInput,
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
      ? conversationView(state)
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
      return conversationView(next);
    }
    return conversationView(attachment.upload === undefined ? current : { ...current, attachmentUpload: attachment.upload });
  }
  const change = preferenceChange(action, input.event?.value);
  if (action === optionsAction) {
    if (!state || !target || result || state.search || state.groupPanel || state.options) return rejected;
    return optionsView({ ...state, options: "menu" }, target);
  }
  if (state?.options) {
    if (!target) return rejected;
    const { options, ...conversation } = state;
    if (action === returnToChat) {
      return options === "removeFriend" ? optionsView({ ...conversation, options: "menu" }, target) :
        conversationView(conversation);
    }
    if (action === removeFriendAction && target.friendship !== undefined && options === "menu" && !result) {
      return optionsView({ ...state, options: "removeFriend" }, target);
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
    if (action === returnToChat) return conversationView(conversation);
    const group = target.key.slice(6);
    const nextPanel = groupAction(input, group, caller, groupPanel);
    if ("accountRequest" in nextPanel || "actionRejected" in nextPanel) return nextPanel;
    if ("exited" in nextPanel) {
      const { members: _members, readThrough: _readThrough, ...remaining } = conversation;
      return conversationView({
        ...remaining, ...emptyHistory,
        entries: remaining.entries.filter(entry => entry.key !== target.key),
      });
    }
    const entries = target.name === nextPanel.details.name ? conversation.entries : conversation.entries.map(entry =>
      entry.key === target.key ? { ...entry, name: nextPanel.details.name } : entry);
    const members = groupPanel?.details.members === nextPanel.details.members ? conversation.members :
      nextPanel.details.members.filter(member => member.id !== caller)
        .map(({ id, name }) => ({ id, name }));
    const next = { ...conversation, groupPanel: nextPanel, entries, ...(members ? { members } : {}) };
    return { widgetVersion: 1, state: next, view: groupView(nextPanel, group, caller) };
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
    return { widgetVersion: 1, state: { ...state, search: page }, view: searchView(page) };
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
      entries: current.entries.filter(entry => entry.key !== target.key) });
  }
  if (syncing && syncDirectory && state && projection) {
    const update = directory(projection);
    const { syncDirectory: _synced, ...current } = state;
    // Preserve the reader's current page and a selected conversation beyond
    // the first page. Only merge rows returned by the current directory read.
    if (current.unreadBefore !== undefined || current.selected != null &&
        !update.entries.some(entry => entry.key === current.selected)) {
      const entries = current.entries.map(entry => update.entries.find(fresh => fresh.key === entry.key) ?? entry);
      return conversationView({ ...current, incoming: update.incoming, entries }, { notify: shouldNotify(input, state, entries) });
    }
    return conversationView({ ...current, entries: update.entries,
      incoming: update.incoming, nextAfter: update.nextAfter,
    }, { notify: shouldNotify(input, state, update.entries) });
  }
  if (syncing && state && target && projection) {
    const updated = window(state, target, projection, caller, false, i18n.base.deletedAccount);
    const first = updated.messages[0], fresh = updated.messages.at(-1);
    const previous = state.messages.filter(item =>
      first && fresh && sequenceOf(item) < sequenceOf(first));
    // Keep already loaded history contiguous. The fresh tail can contain a retraction.
    if (first && previous.length && sequenceOf(previous.at(-1)!) + 1 === sequenceOf(first)) {
      updated.messages = [...previous, ...updated.messages];
      updated.nextBefore = state.nextBefore;
    }
    return conversationView({ ...updated, syncDirectory: true }, {
      notify: shouldNotify(input, state, updated.entries),
    });
  }
  if (action === send && projection?.status !== "sent") return { actionRejected: true };
  if (change && state && target) {
    if (projection?.status === "full") {
      return optionsView(state, target, "conversationLimit");
    }
    if (projection?.status !== "saved") return rejected;
    const saved = fields(projection.entry);
    const confirmed = preferences(saved);
    if (saved.key !== target.key || (change.muted !== undefined && confirmed.muted !== change.muted) ||
        (change.pinned !== undefined && confirmed.pinned !== change.pinned)) return rejected;
    const updated = { ...target, ...confirmed };
    const next = { ...state, entries: state.entries.map(entry => entry.key === target.key ? updated : entry) };
    return optionsView(next, updated);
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
    } else next = window(state, target, projection, caller, action === older, i18n.base.deletedAccount);
  }
  if (next.search) {
    const { search: _finished, ...conversationState } = next;
    next = conversationState;
  }
  const sentOutsideHistory = action === send &&
    !next.messages.some(message => sequenceOf(message) === projection?.sequence);
  const notice = expired ? "retractExpired" : projection === null ? "requestFailed" :
    sentOutsideHistory ? "sentOutsideHistory" : undefined;
  return conversationView(next, { notice, keepStart: action === older || action === newer });
}

export function withdraw(state: State, id: string): State {
  const entries = state.entries.map(entry =>
    entry.key === state.selected && "m" + entry.lastMessageSequence === id
      ? { ...entry, lastMessagePreview: null } : entry);
  return { ...state, entries, messages: state.messages.map(item => {
    if (item.side === undefined || item.text === null) return item;
    if (item.id === id) return { id, side: item.side, sender: item.sender!,
      ...(item.senderDeleted ? { senderDeleted: true as const } : {}),
      ...(item.senderId === undefined ? {} : { senderId: item.senderId }), text: null,
      ...(item.time === undefined ? {} : { time: item.time }) };
    if (item.quote?.id === id) return { ...item, quote: { id, author: item.quote.author } };
    return item;
  }) };
}

export function appendSent(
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
  const original = selection && state.messages.find(message => message.id === selection.id);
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
    if (original.senderDeleted) item.quoteAuthorDeleted = true;
    if (original.attachmentBytes !== undefined) item.quote.text = original.attachmentName ?? ATTACHMENT_MESSAGE;
    else if (range !== undefined) item.quote.text = Array.from(original.text).slice(range.start, range.end).join("");
  }
  const messages = state.messages.filter(message => message.id !== id);
  const after = messages.findIndex(message => sequenceOf(message) > sequence);
  messages.splice(after === -1 ? messages.length : after, 0, item);
  return { ...state, entries, messages };
}

function highlightMentions(conversation: string, body: string) {
  if (!conversation.startsWith("group:")) return {};
  const highlights = mentionHighlights(body);
  return highlights.length === 0 ? {} : { highlights };
}
