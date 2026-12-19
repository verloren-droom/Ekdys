import assert from "node:assert/strict";
import test from "node:test";
import { compileMessage } from "../../../sdk/ts/tools/catalog.mjs";
import { dartMessages } from "./localize.mjs";

function render(key, base, variant = base) {
  const table = (name, text) => new Map([
    ["languageName", compileMessage(name, name)],
    [key, compileMessage(text, key)],
  ]);
  return dartMessages({
    defaultLocale: "en",
    messages: new Map([["en", table("English", base)], ["zh-Hant-TW", table("繁體中文", variant)]]),
    keysByDomain: new Map([["mail", ["languageName", key]]]),
  });
}

test("Dart messages preserve literal text while reordering typed placeholders", () => {
  const output = render("sent", "It's $5 \\ {{code}} · {name}: {n:int}", "{n:int} · {name} {name} {{code}}");
  assert.ok(output.includes("String sent({required String name, required int n})"));
  assert.ok(output.includes("It\\'s \\$5 \\\\ {{code}} · ${name}: ${n}"));
  assert.ok(output.includes("${n} · ${name} ${name} {{code}}"));
  assert.ok(output.includes("languageCode: 'zh', scriptCode: 'Hant', countryCode: 'TW'"));
  assert.ok(render("plain", "Ekdys").includes("String get plain => 'Ekdys';"));
});

test("incompatible Dart identifiers fail at the defining group and key", () => {
  for (const key of ["return", "class", "selectedLanguage", "hashCode", "runtimeType"]) {
    assert.throws(() => render(key, "Title"), /mail\.json: reserved Dart key/u);
  }
  for (const name of ["if", "for", "selectedLanguage"]) {
    assert.throws(() => render("sent", "To {" + name + "}"), /mail\.json#sent: reserved Dart parameter/u);
  }
});
