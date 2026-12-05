import { utf8Bytes, validUnicode } from "./validation.js";

export const MAX_JSON_BYTES = 65_536;
export const MAX_JSON_DEPTH = 32;

export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue };

export class ValidationError extends Error {
  readonly code: "invalid_manifest" | "invalid_json";
  readonly path: string;

  constructor(
    code: "invalid_manifest" | "invalid_json",
    path: string,
    message: string,
  ) {
    super(`${path}: ${message}`);
    this.name = "ValidationError";
    this.code = code;
    this.path = path;
  }
}

export function readJson(text: string, maxBytes: number, code: "invalid_manifest" | "invalid_json"): unknown {
  // ASCII is already valid Unicode and its UTF-8 length equals code units.
  // Native scanning avoids two JS walks over common bounded hex/JSON bodies;
  // non-ASCII retains the complete original scalar and UTF-8 byte checks.
  if (typeof text !== "string" || text.length > maxBytes
    || (/[^\x00-\x7f]/.test(text) && (!validUnicode(text) || utf8Bytes(text) > maxBytes))) {
    throw new ValidationError(code, "$", "JSON text exceeds the byte limit");
  }
  try {
    return JSON.parse(text) as unknown;
  } catch {
    throw new ValidationError(code, "$", "invalid JSON text");
  }
}

/** The syntax was already checked by JSON.parse; only retain per-object key sets. */
export function rejectDuplicateKeys(text: string, code: "invalid_manifest" | "invalid_json"): void {
  scanJsonKeys(text, code);
}

/** Strict text boundary for bounded flat protocols such as media and peers. */
export function readUniqueJson(text: string, maxBytes: number): unknown {
  const value = readJson(text, maxBytes, "invalid_json");
  rejectDuplicateKeys(text, "invalid_json");
  return value;
}

function jsonWhitespace(character: string | undefined): boolean {
  return character === " " || character === "\n" || character === "\r" || character === "\t";
}

/** JSON.parse owns syntax validation. The same key scan can locate one root
 * field's original value bytes without serializing the parsed value again.
 */
function scanJsonKeys(
  text: string, code: "invalid_manifest" | "invalid_json", rootField?: string,
): number | undefined {
  const stack: ({ kind: "array" } | { kind: "object"; keys: Set<string>; expectsKey: boolean })[] = [];
  let fieldStart: number | undefined;
  let fieldBytes: number | undefined;
  for (let index = 0; index < text.length; index++) {
    const character = text[index];
    if (fieldStart !== undefined && fieldBytes === undefined && stack.length === 1 &&
        (character === "," || character === "}")) {
      let end = index;
      while (jsonWhitespace(text[end - 1])) end--;
      fieldBytes = utf8Bytes(text.slice(fieldStart, end));
    }
    if (character === "{") {
      stack.push({ kind: "object", keys: new Set(), expectsKey: true });
    } else if (character === "[") {
      stack.push({ kind: "array" });
    } else if (character === "}" || character === "]") {
      stack.pop();
    } else if (character === ",") {
      const frame = stack.at(-1);
      if (frame?.kind === "object") frame.expectsKey = true;
    } else if (character === '"') {
      const start = index;
      // JSON.parse already checked grammar. Locate quotes natively, then
      // distinguish escaped quotes by the parity of adjacent backslashes.
      // Body bytes never enter the key scanner's structural state machine.
      for (;;) {
        index = text.indexOf('"', index + 1);
        if (index < 0) throw new ValidationError(code, "$", "invalid JSON string");
        let slash = index;
        while (text[slash - 1] === "\\") slash--;
        if ((index - slash) % 2 === 0) break;
      }
      const frame = stack.at(-1);
      if (frame?.kind === "object" && frame.expectsKey) {
        const key = JSON.parse(text.slice(start, index + 1)) as string;
        if (!validUnicode(key) || frame.keys.has(key)) {
          throw new ValidationError(code, "$", "duplicate or invalid object key");
        }
        frame.keys.add(key);
        frame.expectsKey = false;
        if (stack.length === 1 && key === rootField) {
          let start = index + 1;
          while (jsonWhitespace(text[start])) start++;
          start++; // The validated colon between this key and its value.
          while (jsonWhitespace(text[start])) start++;
          fieldStart = start;
        }
      }
    }
  }
  return fieldBytes;
}

/** Parse a bounded payload without converting integers outside JavaScript's safe range. */
export function parseJsonValue(text: string): JsonValue {
  const value = readJson(text, MAX_JSON_BYTES, "invalid_json");
  scanJsonKeys(text, "invalid_json");
  return validateJsonValue(value);
}

/** Retain the original wire size of one root object's field after the same
 * strict JSON, duplicate-key, Unicode, number and nesting validation.
 */
export function parseJsonValueWithFieldBytes(
  text: string, field: string,
): { value: JsonValue; fieldBytes: number | undefined } {
  const value = readJson(text, MAX_JSON_BYTES, "invalid_json");
  const fieldBytes = scanJsonKeys(text, "invalid_json", field);
  return { value: validateJsonValue(value), fieldBytes };
}

function validateJsonValue(value: unknown): JsonValue {
  const pending: { value: unknown; depth: number }[] = [{ value, depth: 0 }];
  while (pending.length > 0) {
    const { value: current, depth } = pending.pop()!;
    if (typeof current === "number") {
      if (!Number.isFinite(current) || (Number.isInteger(current) && !Number.isSafeInteger(current))) {
        throw new ValidationError("invalid_json", "$", "number is not finite or is outside the safe integer range");
      }
    } else if (typeof current === "string") {
      if (!validUnicode(current)) throw new ValidationError("invalid_json", "$", "invalid Unicode scalar value");
    } else if (current !== null && typeof current === "object") {
      if (depth >= MAX_JSON_DEPTH) throw new ValidationError("invalid_json", "$", "maximum JSON nesting depth exceeded");
      for (const [key, item] of Object.entries(current)) {
        if (!validUnicode(key)) throw new ValidationError("invalid_json", "$", "invalid Unicode object key");
        pending.push({ value: item, depth: depth + 1 });
      }
    }
  }
  return value as JsonValue;
}
