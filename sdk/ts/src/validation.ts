export const MAX_PLUGIN_INPUT_BYTES = 2048;
export const MAX_HTTPS_ARGUMENT_BYTES = 2048;
export const MAX_LOCALIZED_LANGUAGES = 4;

export function isLanguageCode(value: string): boolean {
  return value.length >= 2 && value.length <= 3 && !/[^a-z]/u.test(value);
}

/** UTF-8 byte length. An unpaired surrogate counts as a replacement character. */
export function utf8Bytes(value: string): number {
  let bytes = 0;
  for (const character of value) {
    const code = character.codePointAt(0)!;
    bytes += code <= 0x7f ? 1 : code <= 0x7ff ? 2 : code <= 0xffff ? 3 : 4;
  }
  return bytes;
}

/** Check that every UTF-16 surrogate belongs to a valid pair. */
export function validUnicode(value: string): boolean {
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = value.charCodeAt(++index);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return false;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      return false;
    }
  }
  return true;
}

export function hasExactFields(value: object, fields: readonly string[]): boolean {
  return Object.keys(value).length === fields.length && fields.every((field) => Object.hasOwn(value, field));
}

/** Snapshot exact own data fields without invoking getters. The returned
 * values are stable even when the caller later changes the original object.
 */
export function ownDataFields<const Fields extends readonly string[]>(
  value: unknown, fields: Fields,
): Record<Fields[number], unknown> | undefined {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return undefined;
  const descriptors = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(descriptors).length !== fields.length) return undefined;
  const snapshot = Object.create(null) as Record<string, unknown>;
  for (const name of fields) {
    const descriptor = descriptors[name];
    if (!descriptor?.enumerable || !("value" in descriptor)) return undefined;
    snapshot[name] = descriptor.value;
  }
  return snapshot;
}

export function safeInteger(value: unknown, allowZero = false): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= (allowZero ? 0 : 1);
}

/** Record revisions cross JSON as canonical decimal strings, up to i64::MAX. */
export function recordRevision(value: unknown): value is string {
  const maximum = "9223372036854775807";
  return typeof value === "string" && value.length >= 1 && value.length <= maximum.length &&
    value[0] !== "0" && !/[^0-9]/u.test(value) &&
    (value.length < maximum.length || value <= maximum);
}

export function recordId(value: unknown): value is string {
  return typeof value === "string" && value.length >= 1 && value.length <= 64 && !/[^a-z0-9_.:-]/u.test(value);
}

export function boundedText(value: unknown, maxBytes: number, nonblank = false): value is string {
  return typeof value === "string" &&
    (!nonblank || value.trim().length > 0) &&
    !/[\u0000-\u001f\u007f-\u009f]/u.test(value) &&
    utf8Bytes(value) <= maxBytes;
}

/** Single-line presentation titles; shaping joiners and emoji remain usable. */
export function displayTitle(value: unknown, maxBytes = 128): value is string {
  return boundedText(value, maxBytes, true) &&
    !/[\u00ad\u034f\u061c\u115f-\u1160\u17b4-\u17b5\u180e\u200b\u200e-\u200f\u2028-\u202e\u2060-\u206f\u2800\u3164\uffa0\ufeff\ufff9-\ufffb\u{13430}-\u{13455}\u{1bca0}-\u{1bca3}\u{1d173}-\u{1d17a}]/u.test(value) &&
    [...value].some((c) => c.trim().length > 0 &&
      !/[\u180b-\u180f\u200c-\u200d\ufe00-\ufe0f\u{e0000}-\u{e0fff}]/u.test(c));
}

export function shortIdentifier(value: unknown): value is string {
  return typeof value === "string" && value.length >= 1 && value.length <= 32 &&
    /^[a-z]/u.test(value) && !/[^a-z0-9-]/u.test(value);
}

export function dottedIdentifier(value: unknown): value is string {
  return typeof value === "string" && value.length <= 96 && !/[^a-z0-9.-]/u.test(value) &&
    /^[a-z][a-z0-9-]*(?:\.[a-z][a-z0-9-]*)+$/u.test(value);
}

export function errorCode(value: unknown): value is string {
  return typeof value === "string" && value.length >= 1 && value.length <= 64 &&
    /^[a-z]/u.test(value) && !/[^a-z0-9_]/u.test(value);
}

export function hexIdentifier(value: unknown, bytes: number): value is string {
  return typeof value === "string" && value.length === bytes * 2 && !/[^0-9a-f]/u.test(value);
}
