import { utf8Bytes, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { messageExcerpt, utf8Prefix } from "../shared/message-excerpt.js";
import { account, cursor, exact, identifier, invalid, object, positiveSequence, type Fields } from "./records.js";
import { messageText, normalizeForMatch } from "./text.js";

import { ATTACHMENT_MESSAGE, attachmentFormatMask, parseAttachmentReference, type AttachmentReference, type AttachmentFormat } from "../shared/attachments.js";
import { MAX_MESSAGES, MAX_TEXT_BYTES } from "../shared/limits.js";
const MAX_QUERY_BYTES = 96;
const MAX_QUOTE_BYTES = 96;

const PAGE_SIZE = 2;
const MAX_REPLY_BYTES = 2048;
// Leave room in the host's 32 KiB record for the group roster and pending requests.
const MAX_MESSAGE_HISTORY_BYTES = 28 * 1024;

type WindowPosition =
  | { kind: "before"; cursor: number | null }
  | { kind: "after" | "around"; cursor: number };
type WindowCommand = { operation: "conversation_window"; position: WindowPosition; acknowledge?: true };

type Quote = { start: number; end: number };

function quoteRange(input: JsonValue): Quote {
  const range = object(input);
  const { start, end } = range;
  if (!exact(range, "start", "end") || !cursor(start, MAX_TEXT_BYTES) ||
      !positiveSequence(end, MAX_TEXT_BYTES) || start >= end) invalid();
  return { start, end };
}

function fragment(text: string, { start, end }: Quote): string | undefined {
  const points = Array.from(text);
  if (end > points.length) return undefined;
  const excerpt = points.slice(start, end).join("");
  return messageText(excerpt, MAX_QUOTE_BYTES) ? excerpt : undefined;
}

function sameQuote(first?: Quote, second?: Quote): boolean {
  return first?.start === second?.start && first?.end === second?.end;
}

export type Message<Sender extends string> = { from: Sender } & ({
  token: string;
  text: string | null;
  sentAt?: number;
  masked?: true;
  attachment?: AttachmentReference;
  attachmentSlot?: never;
  replyTo?: number;
  quote?: Quote;
} | {
  text: null;
  attachmentSlot?: number;
  token?: never;
  sentAt?: never;
  masked?: never;
  attachment?: never;
  replyTo?: never;
  quote?: never;
});
export type MessageCommand =
  | { operation: "send"; token: string; text: string; attachment?: AttachmentReference; replyTo?: number; quote?: Quote }
  | { operation: "receipt"; token: string }
  | { operation: "retract"; sequence: number }
  | { operation: "message_at"; sequence: number }
  | { operation: "history"; before: number | null }
  | { operation: "search"; before: number | null; query: string; sender?: string }
  | { operation: "sync"; after: number };
export type ReadCommand =
  | { operation: "read_status" }
  | { operation: "conversation_preview"; metadataOnly: boolean }
  | { operation: "mark_read"; through: number };

export function messageCommand(fields: Fields, selector: "peer" | "group"): MessageCommand | ReadCommand | WindowCommand {
  const { operation, token, text, before, after, through, replyTo, quote, sequence } = fields;
  switch (operation) {
    case "send": {
      const required = ["operation", selector, "token", "text"];
      if (replyTo !== undefined) required.push("replyTo");
      if (quote !== undefined) required.push("quote");
      if (exact(fields, ...required) && identifier(token) && messageText(text, MAX_TEXT_BYTES) &&
          (quote === undefined || replyTo !== undefined) &&
          (replyTo === undefined || positiveSequence(replyTo, MAX_MESSAGES))) {
        return { operation, token, text, ...(replyTo === undefined ? {} : { replyTo }),
          ...(quote === undefined ? {} : { quote: quoteRange(quote) }) };
      }
      break;
    }
    case "retract":
    case "message_at":
      if (exact(fields, "operation", selector, "sequence") && positiveSequence(sequence, MAX_MESSAGES)) {
        return { operation, sequence };
      }
      break;
    case "receipt":
      if (exact(fields, "operation", selector, "token") && identifier(token)) return { operation, token };
      break;
    case "conversation_window": {
      const { around } = fields;
      if (exact(fields, "operation", selector, "before", "acknowledge") && before === null && fields.acknowledge === true) {
        return { operation, position: { kind: "before", cursor: null }, acknowledge: true };
      }
      if (exact(fields, "operation", selector, "before") &&
          (before === null || positiveSequence(before, MAX_MESSAGES + 1))) {
        return { operation, position: { kind: "before", cursor: before } };
      }
      if (exact(fields, "operation", selector, "after") && cursor(after, MAX_MESSAGES)) {
        return { operation, position: { kind: "after", cursor: after } };
      }
      if (exact(fields, "operation", selector, "around") && positiveSequence(around, MAX_MESSAGES)) {
        return { operation, position: { kind: "around", cursor: around } };
      }
      break;
    }
    case "history":
    case "search": {
      if (before !== null && !positiveSequence(before, MAX_MESSAGES + 1)) break;
      const required = ["operation", selector, "before"];
      if (operation === "history") {
        if (exact(fields, ...required)) return { operation, before };
        break;
      }
      const { query, sender } = fields;
      required.push("query");
      if (sender !== undefined) required.push("sender");
      if (!exact(fields, ...required) || !messageText(query, MAX_QUERY_BYTES)) break;
      const normalized = normalizeForMatch(query).trim();
      const visible = normalized.replace(/\p{Default_Ignorable_Code_Point}/gu, "");
      if (!/[\p{L}\p{N}\p{P}\p{S}]/u.test(visible)) break;
      return {
        operation, before, query: normalized,
        ...(sender === undefined ? {} : { sender: `user:${account(sender, "user:")}` }),
      };
    }
    case "sync":
      if (exact(fields, "operation", selector, "after") && cursor(after, MAX_MESSAGES)) {
        return { operation, after };
      }
      break;
    case "read_status":
      if (exact(fields, "operation", selector)) return { operation };
      break;
    case "conversation_preview": {
      const { metadataOnly } = fields;
      const optional = metadataOnly === undefined ? [] : ["metadataOnly"];
      if ((metadataOnly === undefined || typeof metadataOnly === "boolean") &&
          exact(fields, "operation", selector, ...optional)) {
        return { operation, metadataOnly: metadataOnly === true };
      }
      break;
    }
    case "mark_read":
      if (exact(fields, "operation", selector, "through") && cursor(through, MAX_MESSAGES)) {
        return { operation, through };
      }
      break;
  }
  return invalid();
}

export function parseMessages<Sender extends string>(
  value: JsonValue | undefined, isSender: (value: unknown) => value is Sender,
): Message<Sender>[] {
  if (!Array.isArray(value) || value.length > MAX_MESSAGES) invalid();
  const tokens = new Set<string>();
  let nextSlot = 1;
  return value.map((entry, index) => {
    const message = object(entry);
    const { from, token, text, sentAt, masked, replyTo, quote, attachment, attachmentSlot } = message;
    if (!isSender(from)) invalid();
    if (token === undefined && text === null) {
      if (exact(message, "from", "text")) return { from, text };
      if (exact(message, "from", "text", "attachmentSlot") && attachmentSlot === nextSlot) {
        nextSlot++;
        return { from, text, attachmentSlot };
      }
      return invalid();
    }
    const fields = ["from", "token", "text"];
    if (sentAt !== undefined) fields.push("sentAt");
    if (masked !== undefined) fields.push("masked");
    if (attachment !== undefined) fields.push("attachment");
    if (replyTo !== undefined) fields.push("replyTo");
    if (quote !== undefined) fields.push("quote");
    if (!exact(message, ...fields) || !identifier(token) ||
        (text !== null && !messageText(text, MAX_TEXT_BYTES)) ||
        (sentAt !== undefined && !positiveSequence(sentAt)) ||
        (attachment !== undefined && ((text !== null && text !== ATTACHMENT_MESSAGE) || masked !== undefined || replyTo !== undefined)) ||
        (masked !== undefined && (masked !== true || text === null)) ||
        (quote !== undefined && replyTo === undefined) ||
        (replyTo !== undefined && (text === null || !positiveSequence(replyTo, index)))) invalid();
    const key = from + token;
    if (tokens.has(key)) invalid();
    tokens.add(key);
    const reference = attachment === undefined ? undefined : parseAttachmentReference(attachment);
    if (reference === null || (reference !== undefined && reference.slot !== nextSlot++)) invalid();
    return { from, token, text, ...(sentAt === undefined ? {} : { sentAt }),
      ...(masked === true ? { masked } : {}),
      ...(reference === undefined ? {} : { attachment: reference }),
      ...(replyTo === undefined ? {} : { replyTo }),
      ...(quote === undefined ? {} : { quote: quoteRange(quote) }) };
  });
}

export function eraseMessages<Sender extends string>(messages: Message<Sender>[], sender: Sender): boolean {
  let changed = false;
  for (const [index, message] of messages.entries()) {
    if (message.from === sender && message.token !== undefined) {
      const slot = message.attachment?.slot;
      messages[index] = { from: sender, text: null, ...(slot === undefined ? {} : { attachmentSlot: slot }) };
      changed = true;
    } else if (message.quote !== undefined && message.replyTo !== undefined &&
        messages[message.replyTo - 1]?.from === sender) {
      delete message.quote;
      changed = true;
    }
  }
  return changed;
}

function project<Sender extends string>(
  messages: Message<Sender>[], sequence: number,
  displaySender: (sender: Sender) => string, joinedThrough: number,
) {
  const { from, text, replyTo, quote, attachment } = messages[sequence - 1]!;
  const visibleReply = replyTo !== undefined && replyTo > joinedThrough ? replyTo : undefined;
  const original = visibleReply === undefined || quote === undefined ? null : messages[visibleReply - 1]?.text;
  const excerpt = typeof original === "string" && quote !== undefined ? fragment(original, quote) : undefined;
  return {
    sequence,
    sender: displaySender(from),
    text,
    ...(text === null || attachment === undefined ? {} : { attachment }),
    ...(visibleReply === undefined ? {} : { replyTo: visibleReply }),
    ...(excerpt === undefined ? {} : { quote: excerpt }),
  };
}

function exceedsPageBudget(result: { messages: JsonValue[] }): boolean {
  return utf8Bytes(JSON.stringify(result)) > MAX_REPLY_BYTES;
}

function sendTime<Sender extends string>(message: Message<Sender>) {
  const { sentAt } = message;
  return sentAt === undefined ? {} : { sentAt };
}

type WindowMessage = {
  sequence: number;
  sender: string;
  text: string | null;
  sentAt?: number;
  attachment?: AttachmentReference;
  reference?: { sequence: number; sender: string; text?: string };
};

function projectWithReference<Sender extends string>(
  messages: Message<Sender>[], sequence: number,
  displaySender: (sender: Sender) => string, joinedThrough: number,
): WindowMessage {
  const { replyTo, quote, ...message } = project(messages, sequence, displaySender, joinedThrough);
  const timed = { ...message, ...sendTime(messages[sequence - 1]!) };
  if (replyTo === undefined) return timed;
  const original = messages[replyTo - 1]!;
  return { ...timed, reference: {
    sequence: replyTo,
    sender: displaySender(original.from),
    ...(original.text === null ? {} : { text: original.attachment === undefined
      ? quote ?? utf8Prefix(original.text.trimStart(), MAX_QUOTE_BYTES).trimEnd()
      : original.attachment.name ?? ATTACHMENT_MESSAGE }),
  } };
}

function historyEnd(before: number | null, joinedThrough: number, latest: number): number {
  const end = before === null ? latest : before - 1;
  if (end < joinedThrough || end > latest) invalid();
  return end;
}

export function conversationWindow<Sender extends string>(
  messages: Message<Sender>[], position: WindowPosition,
  caller: Sender, readThrough: number, displaySender: (sender: Sender) => string,
  joinedThrough: number, attachments: { formats: AttachmentFormat[]; maxBytes: number; maxCount: number }, name?: string, members?: string[],
) {
  const latest = messages.length;
  let start: number;
  let end: number;
  switch (position.kind) {
    case "before":
      end = historyEnd(position.cursor, joinedThrough, latest);
      start = Math.max(joinedThrough, end - PAGE_SIZE);
      break;
    case "after":
      if (position.cursor > latest) invalid();
      start = Math.max(joinedThrough, position.cursor);
      end = Math.min(start + PAGE_SIZE, latest);
      break;
    case "around":
      if (position.cursor <= joinedThrough || position.cursor > latest) invalid();
      start = Math.max(joinedThrough, position.cursor - PAGE_SIZE);
      end = Math.min(start + PAGE_SIZE, latest);
      break;
  }
  const entries: WindowMessage[] = [];
  for (let sequence = start + 1; sequence <= end; sequence++) {
    entries.push(projectWithReference(messages, sequence, displaySender, joinedThrough));
  }
  const result = {
    messages: entries,
    formatMask: attachmentFormatMask(attachments.formats),
    maxBytes: attachments.maxBytes,
    maxCount: attachments.maxCount,
    nextBefore: start > joinedThrough ? start + 1 : null,
    nextAfter: end < latest ? end : null,
    latestSequence: latest > joinedThrough ? latest : null,
    readThrough,
    unreadCount: unread(messages, caller, readThrough),
    ...(name === undefined ? {} : { name }),
    ...(members === undefined ? {} : { members }),
  };
  if (!exceedsPageBudget(result)) return result;
  if (entries.length > 1) {
    if (position.kind === "after" || position.kind === "around" && position.cursor === start + 1) {
      entries.pop();
      result.nextAfter = end - 1;
    } else {
      entries.shift();
      result.nextBefore = start + 2;
    }
    if (!exceedsPageBudget(result)) return result;
  }
  // The directory already supplies the title. Keep the message and its
  // reference readable when a full group roster leaves little room.
  delete result.name;
  const reference = entries[0]?.reference;
  if (reference?.text !== undefined) {
    const points = Array.from(reference.text.trimStart());
    reference.text = "";
    let remaining = MAX_REPLY_BYTES - utf8Bytes(JSON.stringify(result));
    for (const point of points) {
      remaining -= point === "\\" || point === '"' ? 2 : utf8Bytes(point);
      if (remaining < 0) break;
      reference.text += point;
    }
  }
  if (exceedsPageBudget(result)) invalid();
  return result;
}

export function directorySummary<Sender extends string>(
  messages: Message<Sender>[], caller: Sender, readThrough: number, joinedThrough: number,
) {
  const last = messages.length > joinedThrough ? messages.at(-1) : undefined;
  return { unreadCount: unread(messages, caller, readThrough),
    ...(last === undefined ? {} : {
      lastMessageSequence: messages.length,
      lastMessagePreview: last.text === null ? null : messageExcerpt(last.text),
    }),
    ...(last?.sentAt === undefined ? {} : { lastMessageAt: last.sentAt }) };
}

export function preview<Sender extends string>(
  messages: Message<Sender>[], caller: Sender, readThrough: number,
  displaySender: (sender: Sender) => string, joinedThrough: number, metadataOnly: boolean,
) {
  const sequence = messages.length;
  const message = sequence > joinedThrough ? messages[sequence - 1] : undefined;
  const reading = { readThrough, unreadCount: unread(messages, caller, readThrough) };
  if (metadataOnly) {
    return { ...reading, lastMessageAt: message?.sentAt ?? null };
  }
  const lastMessage = message === undefined
    ? null
    : { ...project(messages, sequence, displaySender, joinedThrough), ...sendTime(message) };
  return { ...reading, lastMessage };
}

export function applyMessage<Sender extends string>(
  messages: Message<Sender>[], command: MessageCommand, caller: Sender,
  displaySender: (sender: Sender) => string, joinedThrough: number,
  policy: { checkSend: (text: string) => { text: string } | "muted" | "mention_unavailable"; mask: (text: string) => string; retractWindow: () => number },
): { changed: boolean; response: JsonValue } {
  function page(start: number, end: number) {
    return messages.slice(start, end).map((_, index) =>
      project(messages, start + index + 1, displaySender, joinedThrough));
  }

  let response: JsonValue;
  switch (command.operation) {
    case "message_at": {
      const { sequence } = command;
      if (sequence <= joinedThrough || sequence > messages.length) invalid();
      response = projectWithReference(messages, sequence, displaySender, joinedThrough);
      break;
    }
    case "history": {
      const end = historyEnd(command.before, joinedThrough, messages.length);
      const start = Math.max(joinedThrough, end - PAGE_SIZE);
      const window = { messages: page(start, end), nextBefore: start === joinedThrough ? null : start + 1 };
      if (exceedsPageBudget(window)) {
        window.messages.shift();
        window.nextBefore = start + 2;
      }
      response = window;
      break;
    }
    case "search": {
      const matches: ReturnType<typeof project<Sender>>[] = [];
      let nextBefore: number | null = null;
      for (let index = historyEnd(command.before, joinedThrough, messages.length) - 1; index >= joinedThrough; index--) {
        const message = messages[index]!;
        if (message.text === null || message.attachment !== undefined ||
            (command.sender !== undefined && command.sender !== displaySender(message.from)) ||
            !normalizeForMatch(message.text).includes(command.query)) continue;
        if (matches.length === PAGE_SIZE) {
          nextBefore = matches[PAGE_SIZE - 1]!.sequence;
          break;
        }
        matches.push(project(messages, index + 1, displaySender, joinedThrough));
      }
      const window = { messages: matches.reverse(), nextBefore };
      if (exceedsPageBudget(window)) {
        window.messages.shift();
        window.nextBefore = window.messages[0]!.sequence;
      }
      response = window;
      break;
    }
    case "sync": {
      if (command.after > messages.length) invalid();
      const start = Math.max(joinedThrough, command.after);
      const cursor = Math.min(messages.length, start + PAGE_SIZE);
      const retracted: number[] = [];
      for (let index = joinedThrough; index < messages.length; index++) {
        if (messages[index]?.text === null) retracted.push(index + 1);
      }
      const window = {
        messages: page(start, cursor), cursor, hasMore: cursor < messages.length,
        ...(retracted.length === 0 ? {} : { retracted }),
      };
      if (exceedsPageBudget(window)) {
        window.messages.pop();
        window.cursor--;
        window.hasMore = true;
      }
      response = window;
      break;
    }
    case "retract": {
      const { sequence } = command;
      const original = messages[sequence - 1];
      if (sequence <= joinedThrough || original?.from !== caller) invalid();
      response = { status: "retracted", sequence };
      if (original.text !== null) {
        const now = Date.now();
        if (original.sentAt === undefined || now < original.sentAt || now - original.sentAt >= policy.retractWindow()) {
          return { changed: false, response: { status: "retract_expired", sequence } };
        }
        messages[sequence - 1] = { from: original.from, token: original.token, text: null, sentAt: original.sentAt,
          ...(original.attachment === undefined ? {} : { attachment: original.attachment }) };
        return { changed: true, response };
      }
      break;
    }
    case "receipt":
    case "send": {
      const index = messages.findIndex(message => message.from === caller && message.token === command.token);
      const known = messages[index];
      if (known !== undefined) {
        const sequence = index + 1;
        if (sequence <= joinedThrough) {
          response = { status: command.operation === "receipt" ? "missing" : "token_conflict" };
        } else if (known.text === null) {
          response = { status: "retracted", sequence };
        } else if (command.operation === "receipt" ||
                   ((known.text === command.text || known.masked && known.text === policy.mask(command.text)) &&
                     known.attachment?.slot === command.attachment?.slot && known.attachment?.batchSlot === command.attachment?.batchSlot &&
                     known.attachment?.paged === command.attachment?.paged &&
                     known.attachment?.bytes === command.attachment?.bytes &&
                     known.attachment?.sha256 === command.attachment?.sha256 &&
                     known.attachment?.name === command.attachment?.name &&
                     known.replyTo === command.replyTo && sameQuote(known.quote, command.quote))) {
          response = { status: "sent", sequence, ...sendTime(known), ...(known.masked ? { text: known.text } : {}),
            ...(known.attachment === undefined ? {} : { attachment: known.attachment }) };
        } else {
          response = { status: "token_conflict" };
        }
        break;
      }
      if (command.operation === "receipt") {
        response = { status: "missing" };
        break;
      }
      const { token, text, replyTo, quote, attachment } = command;
      if (replyTo !== undefined) {
        const original = messages[replyTo - 1];
        if (replyTo <= joinedThrough || original === undefined || original.text === null ||
            (quote !== undefined && (original.attachment !== undefined || fragment(original.text, quote) === undefined))) invalid();
      }
      if (messages.length === MAX_MESSAGES) {
        response = { status: "full" };
        break;
      }
      const filtered = policy.checkSend(text);
      if (typeof filtered === "string") return { changed: false, response: { status: filtered } };
      const body = attachment === undefined ? filtered.text : ATTACHMENT_MESSAGE;
      const masked = body !== text;
      const sentAt = Date.now();
      const candidate: Message<Sender> = { from: caller, token, text: body, sentAt,
        ...(attachment === undefined ? {} : { attachment }),
        ...(masked ? { masked: true } : {}),
        ...(replyTo === undefined ? {} : { replyTo }), ...(quote === undefined ? {} : { quote }) };
      if (utf8Bytes(JSON.stringify([...messages, candidate])) > MAX_MESSAGE_HISTORY_BYTES) {
        response = { status: "full" };
        break;
      }
      messages.push(candidate);
      return { changed: true, response: { status: "sent", sequence: messages.length, sentAt, ...(masked ? { text: body } : {}), ...(attachment === undefined ? {} : { attachment }) } };
    }
  }
  return { changed: false, response };
}

export function markRead(command: ReadCommand, previous: number, length: number): number {
  if (command.operation !== "mark_read") return previous;
  if (command.through > length) invalid();
  return Math.max(previous, command.through);
}

export function unread<Sender extends string>(messages: Message<Sender>[], caller: Sender, through: number): number {
  let count = 0;
  for (let index = through; index < messages.length; index++) {
    const message = messages[index]!;
    if (message.from !== caller && message.text !== null) count++;
  }
  return count;
}
