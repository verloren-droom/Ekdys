/** First-party event interfaces. No ambient host or browser APIs are granted by these types. */
import { validInputSelection, type InputSelection } from "./event-input.js";
import { parseJsonValue, parseJsonValueWithFieldBytes, type JsonValue } from "./json.js";
import { MAX_PLUGIN_INPUT_BYTES, boundedText, errorCode, hexIdentifier, hasExactFields, safeInteger, shortIdentifier, utf8Bytes } from "./validation.js";

export type EventView = {
  /** Bind input to the complete view or to its independently revised declaration. */
  inputBinding: "view" | "declaration";
  text: string;
  input: null | { id: string; label: string; maxBytes: number; attachmentPages?: boolean };
  items: { id: string; text: string }[];
};
export type AppEvent = {
  id: number; source: string; object: "main"; kind: "input" | "invoke";
  action: string; value: string; depth: 0 | 1; causation: number | null;
};
/** Rust supplies the accepted state and authenticated event. A null event is
 * initialization; rebuild the view from input state rather than global memory,
 * because the worker process and VM are recreated for each invocation.
 */
export type AppInput = { eventVersion: 1; state: JsonValue; event: AppEvent | null };
/** Proposed next in-memory state, declarative view and application events.
 * Rust validates budgets and current authority before accepting any result.
 * Acceptance confirms an in-memory commit. Persistent records and their
 * receipts use the separate storage interface.
 */
export type AppOutput = {
  eventVersion: 1; state: JsonValue; view: EventView;
  events: { topic: string; payload: JsonValue }[];
};
/** Synchronous application reducer. Use it for domain validation and view
 * generation; request controlled storage through DataHandler separately.
 */
export type AppHandler = (input: AppInput) => AppOutput;
export type ExtensionEvent = {
  id: number; source: string; actor: string; object: "main"; topic: string;
  depth: number; causation: number | null; payload: JsonValue;
};
export type ExtensionInvocation = { action: string; value: string };
/** Event consumer returning at most one proposed application action, or null.
 * Subscribing, reading and invoking each require current Rust authorization;
 * successful return cannot keep a revoked instance's result valid.
 */
export type ExtensionHandler = (input: { eventVersion: 1; state: null; event: ExtensionEvent }) => {
  eventVersion: 1; invocation: ExtensionInvocation | null;
};

function invalid(): never { throw new Error("invalid_event_view"); }
function record(value: JsonValue | undefined, fields: readonly string[]): Record<string, JsonValue> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) invalid();
  if (!hasExactFields(value, fields)) invalid();
  return value;
}

/** Shared Rust/TS boundary; budget compact JSON with integer-valued fields normalized. Validation does not authorize it. */
export function parseEventView(source: string): EventView {
  const value = parseJsonValue(source);
  if (utf8Bytes(JSON.stringify(value)) > 20_480) invalid();
  const view = record(value, ["inputBinding", "text", "input", "items"]);
  if ((view.inputBinding !== "view" && view.inputBinding !== "declaration") || !boundedText(view.text, 256) ||
      !Array.isArray(view.items) || view.items.length > 16) invalid();
  if (view.input !== null) {
    const page = typeof view.input === "object" && Object.hasOwn(view.input, "attachmentPages");
    const input = record(view.input, ["id", "label", "maxBytes", ...(page ? ["attachmentPages"] : [])]);
    if (page && typeof input.attachmentPages !== "boolean") invalid();
    if (!shortIdentifier(input.id) || !boundedText(input.label, 128, true) || typeof input.maxBytes !== "number" ||
        !Number.isInteger(input.maxBytes) || input.maxBytes < 1 || input.maxBytes > MAX_PLUGIN_INPUT_BYTES) invalid();
  }
  const ids = new Set<string>();
  for (const raw of view.items) {
    const item = record(raw, ["id", "text"]);
    if (!shortIdentifier(item.id) || !boundedText(item.text, 768) || ids.has(item.id)) invalid();
    ids.add(item.id);
  }
  return value as EventView;
}

/** An independently retained operation key. Generate it with a trusted secure
 * random source; never replace it merely because a response was lost.
 */
export type EventKey = string;
export type EventPublicationRequest = InputSelection & {
  version: 1; kind: "event"; operation: "publish"; key: EventKey;
};
export type EventLookupRequest = {
  version: 1; kind: "event"; id: number; operation: "lookup"; key: EventKey;
};

/** The authenticated source comes from Rust. Publication neither reads nor
 * replaces application state and does not enqueue an extension notification.
 */
export type EventPublicationInput = {
  publishVersion: 1;
  request: { source: string; key: EventKey; action: string; value: string };
};
export type PublishedEvent = { publishVersion: 1; topic: string; payload: JsonValue };
export type EventPublicationHandler = (input: EventPublicationInput) => PublishedEvent;

type EventResultBase = { version: 1; kind: "event_result"; id: number; key: EventKey };
export type EventResult = EventResultBase & (
  | { status: "committed"; duplicate: boolean }
  | { status: "found"; topic: string; payload: JsonValue }
  | { status: "missing" }
  | { status: "rejected" | "unknown"; code: string }
);

type EventErrorCode = "invalid_event_publication" | "invalid_event_lookup" |
  "invalid_published_event" | "invalid_event_result";

export class EventValidationError extends Error {
  readonly code: EventErrorCode;

  constructor(code: EventErrorCode) {
    super(code);
    this.name = "EventValidationError";
    this.code = code;
  }
}

function invalidPublication(code: EventErrorCode): never { throw new EventValidationError(code); }

function eventKey(value: unknown): value is EventKey {
  return hexIdentifier(value, 16) && value !== "0".repeat(32);
}

function publicationObject(value: JsonValue, fields: readonly string[], code: EventErrorCode): Record<string, JsonValue> {
  if (value === null || typeof value !== "object" || Array.isArray(value) || !hasExactFields(value, fields)) {
    invalidPublication(code);
  }
  return value;
}

function parsePublication<T>(
  source: string, maximum: number, code: EventErrorCode, parse: (text: string) => T,
): T {
  try {
    if (typeof source !== "string" || source.length > maximum || utf8Bytes(source) > maximum) invalidPublication(code);
    return parse(source);
  } catch {
    invalidPublication(code);
  }
}

/** Construct a new publication with the current snapshot and an unused request
 * ID. Retain its key and exact action/value for explicit lookup or same-key
 * reconciliation; this builder provides no grant, replay queue or persistence.
 */
export function createEventPublication(
  id: number, key: EventKey, revision: number, inputRevision: number, action: string, value: string,
): string {
  const code = "invalid_event_publication";
  if (!eventKey(key) || !validInputSelection({ id, revision, inputRevision, action, value })) invalidPublication(code);
  const request: EventPublicationRequest = { version: 1, kind: "event", id, operation: "publish", key,
    revision, inputRevision, action, value };
  const serialized = JSON.stringify(request);
  if (utf8Bytes(serialized) > 16_384) invalidPublication(code);
  return serialized;
}

/** Look up only this authenticated subject's key for the exact admitted package.
 * A missing result describes the current selected database; it is not proof
 * that another copy never committed or that an in-flight operation was undone.
 */
export function createEventLookup(id: number, key: EventKey): string {
  if (!safeInteger(id) || !eventKey(key)) invalidPublication("invalid_event_lookup");
  const request: EventLookupRequest = { version: 1, kind: "event", id, operation: "lookup", key };
  return JSON.stringify(request);
}

/** Preflight the application's selected event using JavaScript's serialized
 * payload size. Rust independently checks its own final compact output budget,
 * authorizes storage and commits it without modifying the live view.
 */
export function parsePublishedEvent(source: string): PublishedEvent {
  const code = "invalid_published_event";
  const parsed = parsePublication(source, 16_384, code, parseJsonValue);
  const event = publicationObject(parsed, ["publishVersion", "topic", "payload"], code);
  if (event.publishVersion !== 1 || !shortIdentifier(event.topic) || event.payload === undefined ||
      utf8Bytes(JSON.stringify(event.payload)) > 2_048) {
    invalidPublication(code);
  }
  return parsed as PublishedEvent;
}

/** A committed result confirms one encrypted event-log transaction. It does
 * not confirm application state, extension execution or another peer's view.
 * After an unknown result or no complete receipt, explicitly query the original
 * key. A repeated publication must retain the exact original action/value.
 * Bound a found payload's original wire bytes; serializing it again can change
 * finite-number formatting across Rust and JavaScript.
 */
export function parseEventResult(source: string): EventResult {
  const code = "invalid_event_result";
  const { value: parsed, fieldBytes } = parsePublication(
    source, 24_576, code, (text) => parseJsonValueWithFieldBytes(text, "payload"),
  );
  const status = parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
    ? parsed.status : undefined;
  const failure = status === "rejected" || status === "unknown";
  const fields = ["version", "kind", "id", "key", "status"];
  if (status === "committed") fields.push("duplicate");
  else if (status === "found") fields.push("topic", "payload");
  else if (failure) fields.push("code");
  const result = publicationObject(parsed, fields, code);
  if (result.version !== 1 || result.kind !== "event_result" || !eventKey(result.key) ||
      !safeInteger(result.id, failure)) invalidPublication(code);
  if (status === "committed") {
    if (typeof result.duplicate !== "boolean") invalidPublication(code);
  } else if (status === "found") {
    if (!shortIdentifier(result.topic) || result.payload === undefined ||
        fieldBytes === undefined || fieldBytes > 2_048) invalidPublication(code);
  } else if (failure) {
    if (!errorCode(result.code)) invalidPublication(code);
    const unknown = result.code === "storage_commit_unknown" || result.code === "storage_commit_unknown_rollback_failed";
    if ((status === "unknown") !== unknown) invalidPublication(code);
  } else if (status !== "missing") {
    invalidPublication(code);
  }
  return parsed as EventResult;
}
