import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { displayTitle, matchLocale } from "../dist/ekdys-sdk.js";
import { readCatalog } from "./catalog.mjs";
import { writeGenerated } from "./generated.mjs";

function overrides({ defaultLocale, messages }) {
  const tags = Array.from(messages.keys());
  const alternatives = tags.filter(tag => tag !== defaultLocale);
  // Include a regional default when it would otherwise be shadowed by a
  // broader translation on the host.
  const available = Object.fromEntries(alternatives.map(tag => [tag, true]));
  return matchLocale(defaultLocale, available) ? tags : alternatives;
}

export function localizeNavigation(manifest, catalog) {
  if (!catalog || !Array.isArray(manifest.contributions)) return;
  const navigation = manifest.contributions.find(item => item?.type === "ui.navigation");
  if (!navigation) return;
  const title = tag => {
    const message = catalog.messages.get(tag).get("title");
    if (!message || message.parameters.size || !displayTitle(message.parts[0])) {
      throw new Error(`${catalog.directory}/${tag}: navigation requires a static title of at most 128 bytes`);
    }
    return message.parts[0];
  };
  navigation.label = title(catalog.defaultLocale);
  navigation.labels = Object.fromEntries(overrides(catalog).map(tag => [tag, title(tag)]));
}

function expression({ parts, parameters }) {
  if (!parameters.size) return JSON.stringify(parts[0]);
  const bindings = new Map();
  const fields = [];
  const checks = [];
  for (const [name, type] of parameters) {
    const id = "p" + bindings.size;
    bindings.set(name, id);
    fields.push(`${name}:${id}`);
    checks.push(type === "int" ? `!Number.isSafeInteger(${id})` : `typeof ${id} !== "string"`);
  }
  const text = parts.map(part => typeof part === "string" ? JSON.stringify(part) : bindings.get(part.name));
  return `({${fields.join(",")}}) => {
    if (${checks.join(" || ")}) throw new Error("invalid_message_arguments");
    return ${text.join(" + ")};
  }`;
}

function moduleSource(catalog) {
  const tables = [];
  for (const [tag, entries] of catalog.messages) {
    const fields = Array.from(entries, ([key, message]) => `${key}:${expression(message)}`);
    tables.push(`${JSON.stringify(tag)}:lazy(() => ({${fields.join(",")}}))`);
  }
  return `import { matchLocale } from "@ekdys/plugin-sdk";
function lazy(create) {
  let messages;
  return () => messages ??= Object.freeze(create());
}
const translations = {${tables.join(",")}};
const defaultLocale = ${JSON.stringify(catalog.defaultLocale)};
export const i18n = Object.freeze({
  defaultLocale,
  get base() { return translations[defaultLocale](); },
  select: tag => (matchLocale(tag, translations) ?? translations[defaultLocale])(),
  overrides(render) {
    const result = {};
    for (const tag of ${JSON.stringify(overrides(catalog))}) result[tag] = render(translations[tag]());
    return result;
  },
});`;
}

/** Keep the virtual module local to this target. Neither build nor preview
 * writes JavaScript into the source tree or re-reads translations mid-build. */
export function messageModule(catalog) {
  const module = join(catalog.directory, "messages.js");
  return {
    name: "ekdys-i18n",
    resolveId(specifier, importer) {
      if (importer === module && specifier === "@ekdys/plugin-sdk") {
        return fileURLToPath(new URL("../dist/ekdys-sdk.js", import.meta.url));
      }
      if (importer && specifier.startsWith(".") && resolve(dirname(importer), specifier) === module) return module;
    },
    load(id) {
      if (id === module) return moduleSource(catalog);
    },
  };
}

function declarations(catalog) {
  const lines = [
    'import type { Localization } from "@ekdys/plugin-sdk";',
    "",
    "export interface Messages {",
  ];
  for (const [key, { parameters }] of catalog.messages.get(catalog.defaultLocale)) {
    const fields = Array.from(parameters, ([name, type]) => `${name}: ${type === "int" ? "number" : "string"}`);
    const type = fields.length ? `(values: { ${fields.join("; ")} }) => string` : "string";
    lines.push(`  readonly ${key}: ${type};`);
  }
  lines.push("}", "", "export declare const i18n: Localization<Messages>;", "");
  return lines.join("\n");
}

export function writeDeclarations(catalog, directory = catalog.directory) {
  const body = catalog && declarations(catalog);
  return writeGenerated(join(directory, "messages.d.ts"), body, {
    // Check a changing schema only before a write. A no-op build needs no
    // second catalog read, and an older preview cannot restore stale types.
    async verify() {
      const fresh = await readCatalog(directory);
      return body === (fresh && declarations(fresh));
    },
  });
}
