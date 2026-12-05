import assert from "node:assert/strict";
import test from "node:test";
import { createLanguageTable, formatMessage, languageMessages, languageAlternatives } from "../dist/ekdys-sdk.js";

test("language catalogs share labels and placeholders and resolve the primary language", () => {
  const en = { title: "Send", total: "{count} items · {size}" };
  const zh = { title: "发送", total: "{size} · {count} 项" };
  const table = createLanguageTable("en", { en, zh });
  assert.equal(languageMessages(table, "zh-CN"), zh);
  assert.equal(languageMessages(table, "de-DE"), en);
  assert.deepEqual(languageAlternatives(table, messages => ({text: messages.title})),
    { zh: { text: "发送" } });
  assert.equal(formatMessage(zh.total, { count: 2, size: "{count} KiB" }), "{count} KiB · 2 项");
  assert.throws(() => formatMessage(en.total, { count: 2 }), /invalid_message_values/u);
  assert.throws(() => createLanguageTable("de", { en, zh }), /invalid_language_table/u);
  assert.throws(() => createLanguageTable("en", { en, zh: { title: "发送" } }), /invalid_language_table/u);
  assert.throws(() => createLanguageTable("en", { en, zh: { ...zh, total: "{size}" } }), /invalid_language_table/u);
  assert.throws(() => createLanguageTable("en", { en, fr: { ...en, title: "\ud800" } }), /invalid_language_table/u);
});
