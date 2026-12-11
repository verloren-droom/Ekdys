import { constants } from "node:fs";
import { open, stat } from "node:fs/promises";
import { join } from "node:path";
import { MAX_JSON_BYTES, createLanguageTable, languageAlternatives, languageMessages, parseJsonValue } from "../dist/ekdys-sdk.js";

const decode = new TextDecoder("utf-8", { fatal: true });

export async function readJson(path) {
  const file = await open(path, constants.O_RDONLY | (constants.O_NONBLOCK ?? 0));
  try {
    const info = await file.stat();
    if (!info.isFile()) throw new Error("expected a regular file");
    const { size } = info;
    if (size > MAX_JSON_BYTES) throw new Error(`JSON exceeds ${MAX_JSON_BYTES} bytes`);
    const data = Buffer.allocUnsafe(size + 1);
    let offset = 0;
    while (offset < data.length) {
      const { bytesRead } = await file.read(data, offset, data.length - offset);
      if (!bytesRead) break;
      offset += bytesRead;
    }
    if (offset !== size) throw new Error("JSON size changed while reading");
    const value = parseJsonValue(decode.decode(data.subarray(0, offset)));
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected a JSON object");
    return value;
  } catch (error) {
    throw new Error(`${path}: ${error.message}`, { cause: error });
  } finally {
    await file.close();
  }
}

export async function fileInfo(path) {
  try {
    const info = await stat(path);
    if (!info.isFile()) throw new Error(`${path}: expected a regular file`);
    return info;
  } catch (error) {
    if (error.code === "ENOENT") return undefined;
    throw error;
  }
}

export async function loadLanguages(directory) {
  const index = join(directory, "index.json");
  if (!await fileInfo(index)) return undefined;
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
  if (!languages || !Array.isArray(manifest.contributions)) return;
  const navigation = manifest.contributions.find(item => item?.type === "ui.navigation");
  if (navigation && typeof languageMessages(languages).title === "string") {
    navigation.label = languageMessages(languages).title;
    navigation.labels = languageAlternatives(languages, messages => messages.title);
  }
}
