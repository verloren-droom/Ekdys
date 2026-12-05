export function contactId(raw: string | undefined, kind: "user" | "group"): string | null {
  const id = raw?.trim().replace(kind === "group" ? /^group:/u : /^user:/u, "");
  return id && /^[0-9a-f]{32}$/u.test(id) && (kind === "user" || !/^0+$/u.test(id)) ? id : null;
}
