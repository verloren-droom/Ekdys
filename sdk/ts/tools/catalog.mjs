import { readdir, realpath } from "node:fs/promises";
import { join } from "node:path";
import { MAX_JSON_BYTES } from "../src/json.ts";
import { isLocaleTag } from "../src/locale.ts";
import { displayTitle, validUnicode } from "../src/validation.ts";
import { info, readJson } from "./files.mjs";

// A literal pair such as {{code}} is used in instructions for mail templates.
// Keep it intact and require every translation to mention the same literal.
const token = /\{\{([a-z][a-zA-Z0-9_]*)\}\}|\{([a-z][a-zA-Z0-9_]*)(:int)?\}|[{}]/gu;
const identifier = /^[a-z][a-zA-Z0-9_]*$/u;

export function compileMessage(value, source) {
  if (!displayTitle(value, MAX_JSON_BYTES) || !validUnicode(value)) {
    throw new Error(`${source}: expected visible single-line text`);
  }
  const parts = [];
  const parameters = new Map();
  const literals = [];
  let offset = 0;
  for (const match of value.matchAll(token)) {
    const [raw, literal, name, integer] = match;
    if (literal) {
      literals.push(literal);
      continue;
    }
    if (!name) throw new Error(`${source}: invalid placeholder`);
    const type = integer ? "int" : "string";
    if (parameters.has(name) && parameters.get(name) !== type) {
      throw new Error(`${source}: conflicting parameter ${name}`);
    }
    parameters.set(name, type);
    parts.push(value.slice(offset, match.index), { name });
    offset = match.index + raw.length;
  }
  parts.push(value.slice(offset));
  const signature = JSON.stringify([Array.from(parameters).sort(), literals.sort()]);
  return { parts, parameters, signature };
}

async function entries(directory) {
  const metadata = await info(directory);
  if (!metadata) return [];
  if (!metadata.isDirectory()) throw new Error(`${directory}: expected a directory`);
  return (await readdir(directory)).filter(name => !name.startsWith(".")).sort();
}

function validateDomains(directory, names, domains) {
  if (!names.length) throw new Error(`${directory}: expected at least one translation group`);
  const unexpected = names.find(name => !/^[a-z][a-z0-9-]*\.json$/u.test(name) || (domains && !domains.has(name)));
  if (unexpected) throw new Error(`${join(directory, unexpected)}: unexpected translation group`);
  if (domains && domains.size !== names.length) {
    const missing = Array.from(domains).find(name => !names.includes(name));
    throw new Error(`${join(directory, missing)}: missing translation group`);
  }
}

async function selectDefault(directory, tags, explicit) {
  const path = join(directory, "manifest.json");
  if (explicit) {
    const data = await readJson(path);
    if (Object.keys(data).length === 1 && tags.includes(data.defaultLocale)) return data.defaultLocale;
    throw new Error(`${path}: specify only defaultLocale, naming an existing language directory`);
  }
  if (tags.length === 1) return tags[0];
  if (tags.includes("en")) return "en";
  throw new Error(`${path}: choose a defaultLocale when there are multiple languages without en`);
}

/** Directory names determine locales and groups. Every consumer, including
 * navigation, uses the same snapshot for the entire build. */
export async function readCatalog(directory) {
  const files = await entries(directory);
  const tags = files.filter(name => name !== "manifest.json" && name !== "messages.d.ts");
  const explicit = files.includes("manifest.json");
  if (!tags.length && !explicit) return;
  const invalid = tags.find(tag => !isLocaleTag(tag));
  if (invalid) throw new Error(`${join(directory, invalid)}: expected a locale directory`);
  // Bundlers identify importers by their physical paths (including macOS /var).
  directory = await realpath(directory);
  const defaultLocale = await selectDefault(directory, tags, explicit);
  let domains;
  const messages = new Map();
  const keysByDomain = new Map();
  for (const tag of new Set([defaultLocale, ...tags])) {
    const folder = join(directory, tag);
    const names = await entries(folder);
    validateDomains(folder, names, domains);
    domains ??= new Set(names);
    const table = new Map();
    for (const name of names) {
      const domain = name.slice(0, -5);
      const file = join(folder, name);
      const data = await readJson(file);
      const keys = Object.keys(data).sort();
      if (!keys.length) throw new Error(`${file}: empty translation group`);
      if (tag === defaultLocale) keysByDomain.set(domain, keys);
      const expected = keysByDomain.get(domain);
      if (keys.length !== expected.length || keys.some((key, index) => key !== expected[index])) {
        const missing = expected.find(key => !Object.hasOwn(data, key));
        const extra = keys.find(key => !expected.includes(key));
        throw new Error(`${file}: inconsistent keys (${missing ?? extra ?? domain})`);
      }
      for (const key of keys) {
        if (!identifier.test(key) || Object.hasOwn(Object.prototype, key) || table.has(key)) {
          throw new Error(`${file}: invalid or duplicate key ${key}`);
        }
        const message = compileMessage(data[key], `${file}#${key}`);
        if (tag !== defaultLocale && message.signature !== messages.get(defaultLocale).get(key).signature) {
          throw new Error(`${file}#${key}: inconsistent placeholders`);
        }
        table.set(key, message);
      }
    }
    messages.set(tag, table);
  }
  return { directory, defaultLocale, keysByDomain, messages };
}
