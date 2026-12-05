/** Client clipboard messages only. These helpers neither grant permissions nor
 * call an OS/WebView API. The trusted CLI binds the current plugin and budget.
 * Declare read/write separately and normally as optional, then request on use.
 */
import { readJson, rejectDuplicateKeys } from "./json.js";
import { hasExactFields, utf8Bytes, validUnicode } from "./validation.js";

export const MAX_CLIPBOARD_TEXT_BYTES = 8192;
export type ClipboardRequest =
  | { clipboardVersion: 1; operation: "read"; maxBytes: number }
  | { clipboardVersion: 1; operation: "write"; text: string };
export type ClipboardResult =
  | { clipboardVersion: 1; operation: "read"; text: string | null }
  | { clipboardVersion: 1; operation: "write" };

export type ClipboardErrorCode =
  | "permission_denied" | "interaction_required" | "policy_denied"
  | "capability_undeclared" | "plugin_disabled" | "authorization_locked"
  | "stale_ticket" | "clipboard_cancelled" | "clipboard_deadline_exceeded"
  | "clipboard_denied" | "clipboard_empty_type" | "clipboard_too_large" | "clipboard_unavailable"
  | "clipboard_write_unknown";
const errors: readonly ClipboardErrorCode[] = [
  "permission_denied", "interaction_required", "policy_denied", "capability_undeclared",
  "plugin_disabled", "authorization_locked", "stale_ticket", "clipboard_cancelled",
  "clipboard_deadline_exceeded", "clipboard_denied", "clipboard_empty_type", "clipboard_too_large",
  "clipboard_unavailable", "clipboard_write_unknown",
];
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
  getClipboardData(options?: { maxBytes?: number; signal?: AbortSignal }): Promise<string | null>;
  setClipboardData(text: string, options?: { signal?: AbortSignal }): Promise<void>;
}

/** Bind once to the trusted client transport; plugin code then calls ordinary
 * get/set methods. The transport owns prompting; these methods never grant or
 * cache permissions, infer approval from OS state, or retry an operation.
 */
export function createClipboardClient(exchange: ClipboardExchange): ClipboardClient {
  async function call(request: ClipboardRequest, signal?: AbortSignal): Promise<ClipboardResult> {
    if (signal?.aborted) throw new ClipboardError("clipboard_cancelled");
    Object.freeze(request);
    let response: Awaited<ReturnType<ClipboardExchange>>;
    const unknown = request.operation === "write" ? "clipboard_write_unknown" : "clipboard_unavailable";
    try { response = await exchange(request, signal); }
    catch { throw new ClipboardError(request.operation === "read" && signal?.aborted ? "clipboard_cancelled" : unknown); }
    if (response !== null && typeof response === "object" && hasExactFields(response, ["error"])
      && "error" in response && errors.includes(response.error)) throw new ClipboardError(response.error);
    if (signal?.aborted) throw new ClipboardError(request.operation === "write" ? "clipboard_write_unknown" : "clipboard_cancelled");
    if (response === null || typeof response !== "object" || !hasExactFields(response, ["result"])
      || !("result" in response) || typeof response.result !== "string") throw new ClipboardError(unknown);
    try { return parseClipboardResult(response.result, request); }
    catch { throw new ClipboardError(unknown); }
  }
  return {
    async getClipboardData(options = {}) {
      const result = await call(createClipboardRead(options.maxBytes), options.signal);
      if (result.operation !== "read") invalid();
      return result.text;
    },
    async setClipboardData(value, options = {}) {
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
  try {
    value = readJson(input, 65_536, "invalid_json");
    rejectDuplicateKeys(input, "invalid_json");
  } catch { return invalid(); }
  if (value === null || typeof value !== "object" || Array.isArray(value)) invalid();
  const record = value as Record<string, unknown>;
  if (record.clipboardVersion !== 1) invalid();
  return record;
}
/** Request one explicit paste. No polling, clipboard history or URI coercion. */
export function createClipboardRead(maxBytes = MAX_CLIPBOARD_TEXT_BYTES): ClipboardRequest {
  if (!Number.isInteger(maxBytes) || maxBytes < 1 || maxBytes > MAX_CLIPBOARD_TEXT_BYTES) invalid();
  return { clipboardVersion: 1, operation: "read", maxBytes };
}
/** Request one copy. A timeout after dispatch has unknown outcome; do not retry. */
export function createClipboardWrite(value: string): ClipboardRequest {
  if (!text(value, MAX_CLIPBOARD_TEXT_BYTES)) invalid();
  return { clipboardVersion: 1, operation: "write", text: value };
}
function checkedRequest(value: Record<string, unknown>): ClipboardRequest {
  if (value.clipboardVersion !== 1) invalid();
  if (value.operation === "read" && hasExactFields(value, ["clipboardVersion", "operation", "maxBytes"])) {
    if (typeof value.maxBytes !== "number") invalid();
    return createClipboardRead(value.maxBytes);
  }
  if (value.operation === "write" && hasExactFields(value, ["clipboardVersion", "operation", "text"])) {
    if (!text(value.text, MAX_CLIPBOARD_TEXT_BYTES)) invalid();
    return createClipboardWrite(value.text);
  }
  return invalid();
}
export function parseClipboardRequest(input: string): ClipboardRequest {
  return checkedRequest(object(input));
}

/** Validate against the original request, including its smaller read budget. */
export function parseClipboardResult(input: string, request: ClipboardRequest): ClipboardResult {
  const checked = checkedRequest(request);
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
