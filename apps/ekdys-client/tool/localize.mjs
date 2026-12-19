import { createHash } from "node:crypto";
import { mkdir } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { readCatalog } from "../../../sdk/ts/tools/catalog.mjs";
import { writeGenerated } from "../../../sdk/ts/tools/generated.mjs";

// The shared catalog checks identifier syntax. Only this target needs Dart's
// reserved words, Object members and the generated language selector.
const reserved = new Set([
  "assert", "break", "case", "catch", "class", "const", "continue", "default", "do", "else", "enum",
  "extends", "false", "final", "finally", "for", "if", "in", "is", "new", "null", "rethrow", "return",
  "super", "switch", "this", "throw", "true", "try", "var", "void", "while", "with", "selectedLanguage",
]);
const members = new Set(["hashCode", "noSuchMethod", "runtimeType", "toString", "int"]);

function quote(text) {
  return text.replace(/[\\'$]/gu, character => "\\" + character);
}

function literal(message) {
  const text = message.parts.map(part => typeof part === "string"
    ? quote(part) : "${" + part.name + "}").join("");
  return `'${text}'`;
}

function locale(tag) {
  const [language, ...subtags] = tag.split("-");
  const fields = [`languageCode: '${language}'`];
  for (const subtag of subtags) {
    const name = subtag.length === 4 ? "scriptCode" : "countryCode";
    fields.push(`${name}: '${subtag}'`);
  }
  return `Locale.fromSubtags(${fields.join(", ")})`;
}

function identifier(tag) {
  return "locale" + tag[0].toUpperCase() + tag.slice(1).replaceAll("-", "");
}

function member(domain, key, variants, tags) {
  const parameters = variants[0].parameters;
  if (reserved.has(key) || members.has(key)) throw new Error(`${domain}.json: reserved Dart key ${key}`);
  for (const name of parameters.keys()) {
    if (reserved.has(name)) throw new Error(`${domain}.json#${key}: reserved Dart parameter ${name}`);
  }
  const values = variants.map(literal);
  if (!parameters.size) {
    if (values.every(value => value === values[0])) return `  String get ${key} => ${values[0]};`;
    return `  String get ${key} => const [${values.join(", ")}][selectedLanguage.index];`;
  }

  const fields = Array.from(parameters, ([name, type]) => `${type === "int" ? "int" : "String"} ${name}`);
  // A translator may reorder or repeat arguments. Never derive the caller's
  // positional order from a translated phrase.
  const args = fields.length === 1 ? fields[0] : "{" + fields.map(field => "required " + field).join(", ") + "}";
  const cases = tags.map((tag, index) => `    ClientLanguage.${identifier(tag)} => ${values[index]},`);
  return [`  String ${key}(${args}) => switch (selectedLanguage) {`, ...cases, "  };"].join("\n");
}

export function dartMessages({ defaultLocale, messages, keysByDomain }) {
  const tags = Array.from(messages.keys());
  const lines = [
    "// dart format off",
    "// ignore_for_file: unnecessary_brace_in_string_interps",
    "import 'dart:ui' show Locale;",
    "",
    "enum ClientLanguage {",
  ];
  for (const tag of tags) {
    const name = messages.get(tag).get("languageName");
    if (!name || name.parameters.size) throw new Error(`${tag}: expected a static languageName`);
    const end = tag === tags.at(-1) ? ";" : ",";
    lines.push(`  ${identifier(tag)}('${tag}', ${locale(tag)}, ${literal(name)})${end}`);
  }
  lines.push("", "  const ClientLanguage(this.tag, this.locale, this.nativeName);",
    "  final String tag;", "  final Locale locale;", "  final String nativeName;", "}", "",
    "const clientLanguages = ClientLanguage.values;",
    `const fallbackLanguage = ClientLanguage.${identifier(defaultLocale)};`,
    "const clientLanguagesByTag = {",
    ...tags.map(tag => `  '${tag}': ClientLanguage.${identifier(tag)},`),
    "};", "", "abstract base class ClientMessages {",
    "  const ClientMessages(this.selectedLanguage);", "  final ClientLanguage selectedLanguage;");
  for (const [domain, keys] of keysByDomain) {
    lines.push("", `  // ${domain}`);
    for (const key of keys) {
      if (key === "languageName") continue;
      lines.push(member(domain, key, tags.map(tag => messages.get(tag).get(key)), tags));
    }
  }
  return [...lines, "}", ""].join("\n");
}

if (import.meta.main) {
  const root = fileURLToPath(new URL("../", import.meta.url));
  const path = join(root, "lib/l10n/messages.g.dart");
  const catalog = await readCatalog(join(root, "i18n"));
  if (!catalog) throw new Error("Missing client translations");
  const [, , fingerprint, option] = process.argv;
  if (!/^[a-f0-9]{64}$/u.test(fingerprint)) throw new Error("Expected the build's input digest");
  const check = option === "--check";
  if (!check) await mkdir(dirname(path), { recursive: true });
  const body = dartMessages(catalog);
  const digest = createHash("sha256").update(body).digest("hex");
  await writeGenerated(path, `// Inputs: ${fingerprint}\n// Body: ${digest}\n${body}`, { check });
}
