import { join } from "node:path";
import {
  createLanguageTable, isLanguageCode, languageAlternatives, languageMessages, MAX_LOCALIZED_LANGUAGES,
} from "../dist/ekdys-sdk.js";
import { fileInfo, readJson } from "./files.mjs";

export async function loadLanguages(directory) {
  const index = join(directory, "index.json");
  if (!await fileInfo(index)) return undefined;
  const { fallback, languages } = await readJson(index);
  if (!Array.isArray(languages) || languages.length > 1 + MAX_LOCALIZED_LANGUAGES || !languages.includes(fallback) ||
      new Set(languages).size !== languages.length ||
      !languages.every(locale => typeof locale === "string" && isLanguageCode(locale))) {
    throw new Error(`${index}: expected a fallback locale and up to ${1 + MAX_LOCALIZED_LANGUAGES} distinct locale codes`);
  }
  const catalogs = Object.create(null);
  for (const locale of languages) {
    const path = join(directory, `${locale}.json`);
    const catalog = await readJson(path);
    if (catalog.locale !== locale || !catalog.messages || Object.keys(catalog).length !== 2) {
      throw new Error(`${path}: expected the selected locale and its messages`);
    }
    catalogs[locale] = catalog.messages;
  }
  return createLanguageTable(fallback, catalogs);
}

export function localizeNavigation(manifest, languages) {
  if (!languages || !Array.isArray(manifest.contributions)) return;
  const navigation = manifest.contributions.find(item => item?.type === "ui.navigation");
  if (navigation && typeof languageMessages(languages).title === "string") {
    navigation.label = languageMessages(languages).title;
    navigation.labels = languageAlternatives(languages, messages => messages.title);
  }
}
