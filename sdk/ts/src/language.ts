import { displayTitle, isLanguageCode, MAX_LOCALIZED_LANGUAGES, validUnicode } from "./validation.js";

type Messages = Readonly<Record<string, string>>;
export type LanguageTable<M extends Messages = Messages> = Readonly<{
  fallback: string;
  catalogs: Readonly<Record<string, M>>;
}>;

const placeholder = /\{([a-z][a-zA-Z0-9_]*)\}/gu;

/** Validate static catalogs before bundling a plugin. */
export function createLanguageTable<M extends Messages>(
  fallback: string, catalogs: Readonly<Record<string, M>>,
): LanguageTable<M> {
  if (!catalogs || typeof catalogs !== "object" || Array.isArray(catalogs)) {
    throw new Error("invalid_language_table");
  }
  const entries = Object.entries(catalogs);
  if (entries.length < 1 || entries.length > 1 + MAX_LOCALIZED_LANGUAGES || !Object.hasOwn(catalogs, fallback) ||
      entries.some(([locale, messages]) => !isLanguageCode(locale) || !messages ||
        typeof messages !== "object" || Array.isArray(messages))) {
    throw new Error("invalid_language_table");
  }
  const source = catalogs[fallback]!;
  const keys = Object.keys(source);
  const parameters = (message: string) => Array.from(message.matchAll(placeholder), match => match[1]).sort().join(",");
  if (keys.length === 0 || keys.length > 256) throw new Error("invalid_language_table");
  for (const [, messages] of entries) {
    if (Object.keys(messages).length !== keys.length) throw new Error("invalid_language_table");
    for (const key of keys) {
      const message = messages[key];
      if (!/^[a-zA-Z][a-zA-Z0-9_.-]{0,63}$/u.test(key) ||
          !Object.hasOwn(messages, key) || !displayTitle(message) || !validUnicode(message) ||
          parameters(message) !== parameters(source[key]!)) throw new Error("invalid_language_table");
    }
  }
  return { fallback, catalogs };
}

/** Select a catalog by primary language, or use the declared fallback. */
export function languageMessages<M extends Messages>(table: LanguageTable<M>, locale?: string): M {
  const primary = locale?.split("-", 1)[0]?.toLowerCase();
  return table.catalogs[primary !== undefined && isLanguageCode(primary) &&
    Object.hasOwn(table.catalogs, primary) ? primary : table.fallback]!;
}

/** Render the alternatives to the fallback language. */
export function languageAlternatives<M extends Messages, T>(
  { fallback, catalogs }: LanguageTable<M>, render: (messages: M) => T,
): Record<string, T> {
  return Object.fromEntries(Object.entries(catalogs)
    .filter(([locale]) => locale !== fallback)
    .map(([locale, messages]) => [locale, render(messages)]));
}

/** Substitute named values once, leaving their contents untouched. */
export function formatMessage(template: string, values: Readonly<Record<string, string | number>>): string {
  return template.replace(placeholder, (_, key: string) => {
    const value = values[key];
    if (!Object.hasOwn(values, key) ||
        (typeof value !== "string" && (typeof value !== "number" || !Number.isFinite(value)))) {
      throw new Error("invalid_message_values");
    }
    return String(value);
  });
}
