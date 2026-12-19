/** The application and plugins use the same platform-independent tag syntax. */
const locale = /^([a-z]{2,3})(?:-([A-Z][a-z]{3}))?(?:-([A-Z]{2}|[0-9]{3}))?$/u;

export function isLocaleTag(value: unknown): value is string {
  return typeof value === "string" && locale.test(value);
}

/** Look up a translation without guessing another region or script. */
export function matchLocale<T>(tag: string, translations: Readonly<Record<string, T>>): T | undefined {
  if (typeof tag !== "string") return;
  const match = locale.exec(tag);
  if (!match) return;
  const [, language, script, region] = match;
  if (Object.hasOwn(translations, tag)) return translations[tag];
  if (script && region) {
    const written = language + "-" + script;
    if (Object.hasOwn(translations, written)) return translations[written];
    const regional = language + "-" + region;
    if (Object.hasOwn(translations, regional)) return translations[regional];
  }
  return Object.hasOwn(translations, language!) ? translations[language!] : undefined;
}

/** Generated for one target from its checked, immutable translation sources. */
export interface Localization<M> {
  readonly defaultLocale: string;
  readonly base: M;
  select(tag: string): M;
  overrides<T>(render: (messages: M) => T): Record<string, T>;
}
