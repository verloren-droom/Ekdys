/** Client clipboard messages only. These helpers neither grant permissions nor
 * call an OS/WebView API. The trusted CLI binds the current plugin and budget.
 * Declare read/write separately and normally as optional, then request on use.
 */
import { readUniqueJson } from "./json.js";
import { transportReply } from "./transfer.js";
import { hasExactFields, operationOf, ownDataFields, utf8Bytes, validUnicode } from "./validation.js";

export const MAX_CLIPBOARD_TEXT_BYTES = 8192;
export type ClipboardRequestOptions =
  | { operation: "read"; maxBytes?: number }
  | { operation: "write"; text: string };
export type ClipboardRequest =
  | { clipboardVersion: 1; operation: "read"; maxBytes: number }
  | { clipboardVersion: 1; operation: "write"; text: string };
export type ClipboardResult =
  | { clipboardVersion: 1; operation: "read"; text: string | null }
  | { clipboardVersion: 1; operation: "write" };

const errors = [
  "permission_denied", "interaction_required", "policy_denied", "capability_undeclared",
  "plugin_disabled", "authorization_locked", "stale_ticket", "clipboard_cancelled",
  "clipboard_deadline_exceeded", "clipboard_denied", "clipboard_empty_type", "clipboard_too_large",
  "clipboard_unavailable", "clipboard_write_unknown",
] as const;
export type ClipboardErrorCode = typeof errors[number];
export class ClipboardError extends Error {
  constructor(readonly code: ClipboardErrorCode) { super(code); this.name = "ClipboardError"; }
}

/** Trusted CLI exchange: one request owns any on-use consent and execution.
 * It must bind the real plugin/user action, original total deadline and native
 * operation budget. No UI context means interaction_required; a denial must not
 * trigger repeated prompts. SDK-side status checks or write retries are absent.
 * This callback is supplied by client assembly, not a new global OS interface.
 */
export type ClipboardExchange = (
  request: ClipboardRequest, signal?: AbortSignal,
) => Promise<{ result: string } | { error: ClipboardErrorCode }>;
export interface ClipboardClient {
  read(options?: { maxBytes?: number; signal?: AbortSignal }): Promise<string | null>;
  write(text: string, options?: { signal?: AbortSignal }): Promise<void>;
}

/** Bind once to the trusted client transport; plugin code then calls ordinary
 * read/write methods. The transport owns prompting; these methods never grant or
 * cache permissions, infer approval from OS state, or retry an operation.
 */
export function createClipboardClient(exchange: ClipboardExchange): ClipboardClient {
  async function call(request: ClipboardRequest, signal?: AbortSignal): Promise<ClipboardResult> {
    if (signal?.aborted) throw new ClipboardError("clipboard_cancelled");
    Object.freeze(request);
    const unknown = request.operation === "write" ? "clipboard_write_unknown" : "clipboard_unavailable";
    let response;
    try { response = transportReply(await exchange(request, signal)); }
    catch { throw new ClipboardError(request.operation === "read" && signal?.aborted ? "clipboard_cancelled" : unknown); }
    if (response && "error" in response) {
      throw new ClipboardError(errors.find(code => code === response.error) ?? unknown);
    }
    if (signal?.aborted) throw new ClipboardError(request.operation === "write" ? "clipboard_write_unknown" : "clipboard_cancelled");
    if (!response) throw new ClipboardError(unknown);
    try { return decodeResult(response.result, request); }
    catch { throw new ClipboardError(unknown); }
  }
  return {
    async read(options = {}) {
      const result = await call(createClipboardRead(options.maxBytes), options.signal);
      if (result.operation !== "read") invalid();
      return result.text;
    },
    async write(value, options = {}) {
      await call(createClipboardWrite(value), options.signal);
    },
  };
}

export class ClipboardValidationError extends Error {
  readonly code = "invalid_clipboard";
  constructor() { super("Invalid clipboard message"); this.name = "ClipboardValidationError"; }
}
function invalid(): never { throw new ClipboardValidationError(); }
function text(value: unknown, limit: number): value is string {
  return typeof value === "string" && validUnicode(value) && utf8Bytes(value) <= limit;
}
function object(input: string): Record<string, unknown> {
  let value: unknown;
  try { value = readUniqueJson(input, 65_536); }
  catch { return invalid(); }
  if (value === null || typeof value !== "object" || Array.isArray(value)) invalid();
  const record = value as Record<string, unknown>;
  if (record.clipboardVersion !== 1) invalid();
  return record;
}
/** Request one explicit paste. No polling, clipboard history or URI coercion. */
function createClipboardRead(maxBytes = MAX_CLIPBOARD_TEXT_BYTES): ClipboardRequest {
  if (!Number.isInteger(maxBytes) || maxBytes < 1 || maxBytes > MAX_CLIPBOARD_TEXT_BYTES) invalid();
  return { clipboardVersion: 1, operation: "read", maxBytes };
}
/** Request one copy. A timeout after dispatch has unknown outcome; do not retry. */
function createClipboardWrite(value: unknown): ClipboardRequest {
  if (!text(value, MAX_CLIPBOARD_TEXT_BYTES)) invalid();
  return { clipboardVersion: 1, operation: "write", text: value };
}
export function clipboardRequest(options: ClipboardRequestOptions): ClipboardRequest {
  if (operationOf(options) === "read") {
    if (Object.hasOwn(options, "maxBytes")) {
      const fields = ownDataFields(options, ["operation", "maxBytes"]);
      if (!fields || fields.operation !== "read" || typeof fields.maxBytes !== "number") invalid();
      return createClipboardRead(fields.maxBytes);
    }
    if (ownDataFields(options, ["operation"])?.operation !== "read") invalid();
    return createClipboardRead();
  }
  const fields = ownDataFields(options, ["operation", "text"]);
  if (!fields || fields.operation !== "write") invalid();
  return createClipboardWrite(fields.text);
}

function checkedRequest(value: Record<string, unknown>): ClipboardRequest {
  if (operationOf(value) === "read") {
    const fields = ownDataFields(value, ["clipboardVersion", "operation", "maxBytes"]);
    if (fields?.clipboardVersion !== 1 || fields.operation !== "read" || typeof fields.maxBytes !== "number") invalid();
    return createClipboardRead(fields.maxBytes);
  }
  const fields = ownDataFields(value, ["clipboardVersion", "operation", "text"]);
  if (fields?.clipboardVersion !== 1 || fields.operation !== "write") invalid();
  return createClipboardWrite(fields.text);
}
export function parseClipboardRequest(input: string): ClipboardRequest {
  return checkedRequest(object(input));
}

/** Validate against the original request, including its smaller read budget. */
export function parseClipboardResult(input: string, request: ClipboardRequest): ClipboardResult {
  return decodeResult(input, checkedRequest(request));
}

/** Bound clients already own a validated, frozen request. */
function decodeResult(input: string, checked: ClipboardRequest): ClipboardResult {
  const value = object(input);
  if (checked.operation === "read" && value.operation === "read"
    && hasExactFields(value, ["clipboardVersion", "operation", "text"])
    && (value.text === null || text(value.text, checked.maxBytes))) {
    return { clipboardVersion: 1, operation: "read", text: value.text };
  }
  if (checked.operation === "write" && value.operation === "write"
    && hasExactFields(value, ["clipboardVersion", "operation"])) {
    return { clipboardVersion: 1, operation: "write" };
  }
  return invalid();
}
