import { MAX_ATTACHMENT_BYTES, MAX_ATTACHMENT_COUNT, attachmentFormats, defaultAttachmentFormats, isAttachmentFormat, type AttachmentFormat } from "../shared/attachments.js";
import { parseJsonValue, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { account, exact, identifier, invalid, object, reply, select, type Fields } from "./records.js";
import { messageText, normalizeForMatch } from "../shared/text.js";

export const MODERATION = "moderation";
const LIMIT = 16;
export const wordListLimits = { items: LIMIT, bytes: 32 } as const;
const DEFAULT_RETRACT_MINUTES = 5;
const MAX_RETRACT_MINUTES = 1440;

type Policy = { terms: string[]; muted: string[]; retractMinutes: number; formats: AttachmentFormat[]; maxCount: number };

function validWindow(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) &&
    value >= 0 && value <= MAX_RETRACT_MINUTES;
}

function term(value: unknown): value is string {
  return messageText(value, wordListLimits.bytes) && value === value.trim() && !/\p{C}/u.test(value);
}

function policy(value: string | null): Policy {
  if (value === null) return { terms: [], muted: [], retractMinutes: DEFAULT_RETRACT_MINUTES, formats: [...defaultAttachmentFormats], maxCount: MAX_ATTACHMENT_COUNT };
  const stored = object(parseJsonValue(value));
  const { terms, muted, retractMinutes = DEFAULT_RETRACT_MINUTES, formats = [...defaultAttachmentFormats], maxBytes = MAX_ATTACHMENT_BYTES, maxCount = MAX_ATTACHMENT_COUNT } = stored;
  const keys = ["retractMinutes", "formats", "maxBytes", "maxCount"].filter(key => Object.hasOwn(stored, key));
  if (!exact(stored, "terms", "muted", ...keys) || !validWindow(retractMinutes) || !validAttachmentLimit(maxBytes) || !validAttachmentCount(maxCount) ||
      !Array.isArray(terms) || terms.length > LIMIT || !terms.every(term) ||
      !terms.every(word => normalizeForMatch(word) === word) || new Set(terms).size !== terms.length ||
      !Array.isArray(muted) || muted.length > LIMIT || !muted.every(identifier) ||
      new Set(muted).size !== muted.length || !Array.isArray(formats) ||
      !formats.every(isAttachmentFormat) || new Set(formats).size !== formats.length) invalid();
  return { terms, muted, retractMinutes, formats, maxCount };
}

export function eraseMute(value: string, target: string): Policy | undefined {
  const current = policy(value);
  const muted = current.muted.filter(id => id !== target);
  return muted.length === current.muted.length ? undefined : { ...current, muted };
}

function validAttachmentLimit(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= MAX_ATTACHMENT_BYTES;
}

function validAttachmentCount(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= MAX_ATTACHMENT_COUNT;
}

export function attachmentPolicy(guard: NonNullable<DataInput["record"]> | undefined) {
  if (guard === undefined) invalid();
  const { formats, maxCount } = policy(guard.value);
  // The widget's in-memory route has its own representation budget.
  const limit = guard.fileTransferLimit;
  const maxBytes = limit === undefined ? MAX_ATTACHMENT_BYTES : Math.min(MAX_ATTACHMENT_BYTES, Number(limit));
  return { formats, maxBytes, maxCount };
}

export function guardsMessage(operation: string): boolean {
  return operation === "send" || operation === "retract";
}

function maskTerms(source: string, terms: string[]): string {
  if (terms.length === 0) return source;
  const normalized = normalizeForMatch(source);
  // Overlaps sharing a start can be masked together. Offsets fit the message byte limit.
  let matchEnds: Uint16Array | undefined;
  for (const word of terms) {
    for (let start = normalized.indexOf(word); start >= 0; start = normalized.indexOf(word, start + 1)) {
      matchEnds ??= new Uint16Array(normalized.length);
      matchEnds[start] = Math.max(matchEnds[start]!, start + word.length);
    }
  }
  if (matchEnds === undefined) return source;

  const compatible = source.normalize("NFKC").replace(/\p{Cf}/gu, "");
  const points = Array.from(source);
  // Only composition, expansion or removed controls require reconstructing source spans.
  const origins: [number, number][] = [];
  if (compatible !== source) {
    let prefix = "";
    let previous = "";
    for (const [index, point] of points.entries()) {
      prefix += point;
      const updated = prefix.normalize("NFKC").replace(/\p{Cf}/gu, "");
      let shared = 0;
      while (shared < previous.length && previous[shared] === updated[shared]) shared++;
      const start = origins[shared]?.[0] ?? index;
      origins.length = shared;
      while (origins.length < updated.length) origins.push([start, index + 1]);
      previous = updated;
    }
  }
  const starts = new Uint16Array(normalized.length);
  const ends = new Uint16Array(normalized.length);
  let units = 0;
  let folded = 0;
  let index = 0;
  for (const point of compatible) {
    const next = folded + point.toLowerCase().length;
    starts.fill(origins[units]?.[0] ?? index, folded, next);
    ends.fill(origins[units + point.length - 1]?.[1] ?? index + 1, folded, next);
    folded = next;
    units += point.length;
    index++;
  }
  if (folded !== normalized.length) return "*".repeat(points.length);
  const masked = new Uint8Array(points.length);
  for (let start = 0; start < matchEnds.length; start++) {
    const end = matchEnds[start]!;
    if (end) masked.fill(1, starts[start]!, ends[end - 1]!);
  }
  return points.map((point, index) => masked[index] ? "*" : point).join("");
}

export function messagePolicy(guard: NonNullable<DataInput["guards"]>[number] | undefined, sender: string) {
  const current = () => {
    if (guard === undefined) invalid();
    return policy(guard.value);
  };
  return {
    checkSend(message: string) {
      const { terms, muted } = current();
      return muted.includes(sender) ? "muted" as const : { text: maskTerms(message, terms) };
    },
    mask(message: string) { return maskTerms(message, current().terms); },
    retractWindow: () => current().retractMinutes * 60_000,
  };
}

export function managePolicy(fields: Fields, record: DataInput["record"]) {
  const { operation, value } = fields;
  if (["policy","term_list","mute_states","window_status","attachment_rules"].includes(String(operation))) {
    if (!exact(fields, "operation")) invalid();
    if (record === undefined) return select(MODERATION);
    const current = policy(record.value);
    if (operation === "attachment_rules") {
      return reply({ formats: current.formats.join(",") || "none", maxCount: current.maxCount });
    }
    if (operation === "term_list") return reply({ entries: current.terms });
    if (operation === "mute_states") return reply({ active: current.muted.map(id => `user:${id}`) });
    if (operation === "window_status") return reply({ retractMinutes: current.retractMinutes });
    return reply({ ...current, muted: current.muted.map(id => `user:${id}`) });
  }
  if (!exact(fields, "operation", "value")) invalid();
  if (operation === "set_formats") {
    if (typeof value !== "string" || value.length > 64) invalid();
    const formats = value.trim().toLowerCase() === "none" ? [] :
      value.split(",").map(format => format.trim().toLowerCase());
    if (!formats.every(isAttachmentFormat) || new Set(formats).size !== formats.length) invalid();
    if (record === undefined) return select(MODERATION);
    const current = policy(record.value);
    const selected = attachmentFormats.filter(format => formats.includes(format));
    return reply({ formats: selected.join(",") || "none" },
      current.formats.join(",") === selected.join(",") ? null : { ...current, formats: selected });
  }
  if (operation === "set_max_count") {
    if (typeof value !== "string" || !/^[1-9][0-9]*$/u.test(value)) invalid();
    const maxCount = Number(value);
    if (!validAttachmentCount(maxCount)) invalid();
    if (record === undefined) return select(MODERATION);
    const current = policy(record.value);
    return reply({ maxCount }, current.maxCount === maxCount ? null : { ...current, maxCount });
  }
  if (operation === "retract_window") {
    if (typeof value !== "string" || value.length > 4) invalid();
    const retractMinutes = Number(value);
    if (!validWindow(retractMinutes) || String(retractMinutes) !== value) invalid();
    if (record === undefined) return select(MODERATION);
    const current = policy(record.value);
    return reply({ retractMinutes }, current.retractMinutes === retractMinutes ? null : {
      ...current, retractMinutes,
    });
  }
  let key: "terms" | "muted";
  let item: string;
  let add: boolean;
  switch (operation) {
    case "word_add":
    case "word_remove":
      if (!term(value)) invalid();
      item = normalizeForMatch(value);
      if (!term(item)) invalid();
      key = "terms";
      add = operation === "word_add";
      break;
    case "mute":
    case "unmute":
      item = account(value, "user:");
      key = "muted";
      add = operation === "mute";
      break;
    default:
      return invalid();
  }
  if (record === undefined) return select(MODERATION);
  const current = policy(record.value);
  const entries = current[key];
  const index = entries.indexOf(item);
  if ((index >= 0) === add) return reply({ status: "unchanged" });
  if (add) {
    if (entries.length === LIMIT) return reply({ status: "full" });
    entries.push(item);
  } else {
    entries.splice(index, 1);
  }
  return reply({ status: "updated" }, current);
}
