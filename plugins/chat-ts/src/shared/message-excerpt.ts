import { utf8Bytes } from "../../../../sdk/ts/dist/ekdys-sdk.js";

/** Keep complete Unicode code points within the field's encoded byte limit. */
export function utf8Prefix(text: string, limit: number): string {
  let end = 0;
  for (const point of text) {
    limit -= utf8Bytes(point);
    if (limit < 0) break;
    end += point.length;
  }
  return text.slice(0, end);
}

export function messageExcerpt(body: string): string {
  const text = body.replace(/[\s\p{Cc}]+/gu, " ").trim();
  const prefix = utf8Prefix(text, 72);
  return prefix.length === text.length ? text : prefix.trimEnd() + "…";
}
