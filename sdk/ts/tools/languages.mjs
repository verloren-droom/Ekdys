import { readFile, stat } from "node:fs/promises";
import { join } from "node:path";
import { createLanguageTable, languageAlternatives, languageMessages, parseJsonValue } from "../dist/ekdys-sdk.js";

const decode = new TextDecoder("utf-8", { fatal: true });

export async function readJson(path) {
  return parseJsonValue(decode.decode(await readFile(path)));
}

export async function fileExists(path) {
  try {
    return (await stat(path)).isFile();
  } catch (error) {
    if (error.code === "ENOENT") return false;
    throw error;
  }
}

export async function loadLanguages(directory) {
  const index = join(directory, "index.json");
  if (!await fileExists(index)) return undefined;
  const { fallback, languages } = await readJson(index);
  if (!Array.isArray(languages) || languages.length > 5 || !languages.includes(fallback) ||
      new Set(languages).size !== languages.length ||
      !languages.every(locale => typeof locale === "string" && /^[a-z]{2,3}$/u.test(locale) && !/[^a-z]/u.test(locale))) {
    throw new Error(`${index}: expected a fallback locale and up to five distinct locale codes`);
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
  const navigation = manifest.contributions?.find(item => item.type === "ui.navigation");
  if (navigation && languages && typeof languageMessages(languages).title === "string") {
    navigation.label = languageMessages(languages).title;
    navigation.labels = languageAlternatives(languages, messages => messages.title);
  }
}
