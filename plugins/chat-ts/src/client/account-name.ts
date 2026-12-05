import { utf8Bytes, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { utf8Prefix } from "../shared/message-excerpt.js";

export function accountName(body: Record<string, JsonValue> | null | undefined, id: string): string {
  const subject = id.startsWith("user:") ? id : "user:" + id;
  const names = body?.accountNames;
  if (names && typeof names === "object" && !Array.isArray(names)) {
    const name = names[subject];
    if (typeof name === "string" && name.length) return name;
  }
  return "User-" + subject.slice(5, 13);
}

// Navigation and menu labels share the widget's 128-byte title limit.
export function accountRoleLabel(role: string, name: string): string {
  const prefix = role + " · ";
  if (utf8Bytes(prefix + name) <= 128) return prefix + name;
  const available = 128 - utf8Bytes(prefix + "…");
  return (prefix + utf8Prefix(name, available)).trimEnd() + "…";
}
