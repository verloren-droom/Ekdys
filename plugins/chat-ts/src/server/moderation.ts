import { MAX_ATTACHMENT_BYTES, MAX_ATTACHMENT_COUNT, attachmentFormats, defaultAttachmentFormats, isAttachmentFormat, type AttachmentFormat } from "../shared/attachments.js";
import { parseJsonValue, type DataInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { account, exact, identifier, invalid, object, reply, select, type Fields } from "./records.js";
import { messageText, normalizeForMatch } from "./text.js";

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
  const hits: [number, number][] = [];
  for (const word of terms) {
    for (let start = normalized.indexOf(word); start >= 0; start = normalized.indexOf(word, start + 1)) {
      hits.push([start, start + word.length]);
    }
  }
  if (hits.length === 0) return source;

  // NFKC can combine or expand source characters. Track each normalized unit
  // back to its source span, then mask overlapping matches together.
  const sourcePoints = Array.from(source);
  let prefix = "";
  let compatible = "";
  const origins: [number, number][] = [];
  for (const [index, point] of sourcePoints.entries()) {
    prefix += point;
    const updated = prefix.normalize("NFKC").replace(/\p{Cf}/gu, "");
    let shared = 0;
    while (shared < compatible.length && compatible[shared] === updated[shared]) shared++;
    const start = origins[shared]?.[0] ?? index;
    origins.length = shared;
    while (origins.length < updated.length) origins.push([start, index + 1]);
    compatible = updated;
  }
  const spans: [number, number][] = [];
  let units = 0;
  for (const point of compatible) {
    const first = origins[units]!;
    const last = origins[units + point.length - 1]!;
    for (let index = 0; index < point.toLowerCase().length; index++) spans.push([first[0], last[1]]);
    units += point.length;
  }
  if (spans.length !== normalized.length) return "*".repeat(sourcePoints.length);
  const masked = new Uint8Array(sourcePoints.length);
  for (const [start, end] of hits) {
    const first = spans[start];
    const last = spans[end - 1];
    if (first && last) masked.fill(1, first[0], last[1]);
  }
  return sourcePoints.map((point, index) => masked[index] ? "*" : point).join("");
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
