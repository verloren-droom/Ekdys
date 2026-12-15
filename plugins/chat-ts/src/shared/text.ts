import { utf8Bytes, validUnicode } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { MAX_QUERY_BYTES } from "./limits.js";

export function messageText(value: unknown, maxBytes: number): value is string {
  if (typeof value !== "string" || !value.trim() || /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u.test(value)) {
    return false;
  }
  return value.length <= maxBytes && validUnicode(value) && utf8Bytes(value) <= maxBytes;
}

export function normalizeForMatch(text: string): string {
  return text.normalize("NFKC").toLowerCase().replace(/\p{Cf}/gu, "");
}

export function searchQuery(value: unknown): string | undefined {
  if (!messageText(value, MAX_QUERY_BYTES)) return undefined;
  const normalized = normalizeForMatch(value).trim();
  const visible = normalized.replace(/\p{Default_Ignorable_Code_Point}/gu, "");
  return /[\p{L}\p{N}\p{P}\p{S}]/u.test(visible) ? normalized : undefined;
}
