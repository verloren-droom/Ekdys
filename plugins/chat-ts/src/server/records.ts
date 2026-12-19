import type { JsonValue, StorageAction } from "@ekdys/plugin-sdk";

export type Fields = Record<string, JsonValue>;

export function invalid(): never {
  throw new Error("chat_request_invalid");
}

export function object(value: JsonValue | undefined): Fields {
  if (value === undefined || value === null || typeof value !== "object" || Array.isArray(value)) {
    invalid();
  }
  return value;
}

export function exact(fields: Fields, ...keys: string[]): boolean {
  return Object.keys(fields).length === keys.length && keys.every(key => Object.hasOwn(fields, key));
}

export function identifier(value: unknown): value is string {
  return typeof value === "string" && value.length === 32 && !/[^0-9a-f]/u.test(value);
}

export function groupId(value: unknown): value is string {
  return identifier(value) && value !== "0".repeat(32);
}

export function account(value: unknown, prefix: "subject:" | "user:"): string {
  if (typeof value !== "string" || !value.startsWith(prefix)) invalid();
  const id = value.slice(prefix.length);
  if (!identifier(id)) invalid();
  return id;
}

export function pair(first: string, second: string): [string, string] {
  if (first === second) invalid();
  return first < second ? [first, second] : [second, first];
}

export function cursor(value: unknown, maximum = Number.MAX_SAFE_INTEGER): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= maximum;
}

export function positiveSequence(value: unknown, maximum = Number.MAX_SAFE_INTEGER): value is number {
  return cursor(value, maximum) && value > 0;
}

export function select(record: string, ...guards: (string | undefined)[]): StorageAction {
  const keys = guards.filter((key): key is string => key !== undefined);
  return { dataVersion: 1, operation: "transform", record, ...(keys.length === 0 ? {} : { guards: keys }) };
}

// The storage record has its own byte budget. Keep the response structured
// until the outer handler attaches authorized display-name references.
export function reply(response: JsonValue, value: JsonValue = null) {
  return { body: object(response), value: value === null ? null : JSON.stringify(value) };
}
