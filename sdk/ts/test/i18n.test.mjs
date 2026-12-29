import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, stat, symlink, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { locales, widgets } from "../dist/ekdys-sdk.js";
import { bundleScript } from "../tools/bundle.mjs";
import { readCatalog } from "../tools/catalog.mjs";
import { writeGenerated } from "../tools/generated.mjs";
import { localizeNavigation, messageModule, writeDeclarations } from "../tools/messages.mjs";

const fixtures = JSON.parse(await readFile(new URL("../../../tests/fixtures/locales.json", import.meta.url)));
test("locale spelling and selection match the host fixtures", () => {
  for (const tag of fixtures.valid) assert.ok(locales.isTag(tag), tag);
  for (const tag of [...fixtures.invalid, 1, null, undefined, {}]) assert.equal(locales.isTag(tag), false);
  for (const [tag, available, expected] of fixtures.matches) {
    const table = Object.fromEntries(available.map(key => [key, key]));
    assert.equal(locales.match(tag, table) ?? null, expected, tag);
  }
  assert.equal(locales.match("zh", Object.create({zh: "inherited"})), undefined);
});

async function setup(t) {
  const project = await mkdtemp(join(tmpdir(), "Ekdys i18n "));
  t.after(() => rm(project, { recursive: true, force: true }));
  const directory = join(project, "src", "client", "i18n");
  const write = (file, value) => writeFile(join(directory, file), typeof value === "string" ||
    Buffer.isBuffer(value) ? value : JSON.stringify(value));
  const manifest = { defaultLocale: "en" };
  const english = { title: "Mail", inbox: "{n:int}: {sender} · {sender} · {{code}}" };
  const chinese = { title: "邮件", inbox: "{{code}} · {sender} · {n:int}" };
  for (const [tag, entries] of [["en", english], ["zh", chinese]]) {
    await mkdir(join(directory, tag), { recursive: true });
    await write(`${tag}/shell.json`, entries);
    await write(`${tag}/account.json`, { user: "User" });
  }
  return { project, directory, write, manifest, english, chinese };
}

async function bundle(project, catalog) {
  const input = join(project, "src", "client", "plugin.ts");
  await writeFile(input, 'import { i18n } from "./i18n/messages.js"; globalThis.result = i18n;');
  const { code } = await bundleScript({ input, cwd: project, platform: "neutral", plugins: [messageModule(catalog)] });
  const context = {};
  runInNewContext(code, context);
  return context.result;
}

test("one immutable snapshot drives navigation, typed functions and overrides", async t => {
  const { project, directory, write, chinese } = await setup(t);
  const catalog = await readCatalog(directory);
  await write("zh/shell.json", { ...chinese, title: "后续修改" });
  const manifest = { contributions: [{ type: "ui.navigation" }] };
  localizeNavigation(manifest, catalog);
  assert.deepEqual(manifest.contributions[0], { type: "ui.navigation", label: "Mail", labels: { zh: "邮件" } });
  const i18n = await bundle(project, catalog);
  const values = { n: 7, sender: "{n:int} $&" };
  assert.equal(i18n.base.inbox(values), "7: {n:int} $& · {n:int} $& · {{code}}");
  assert.equal(i18n.select("zh-Hans-CN").inbox(values), "{{code}} · {n:int} $& · 7");
  assert.equal(i18n.select("fr-CA"), i18n.base);
  assert.deepEqual({ ...i18n.overrides(m => m.title) }, { zh: "邮件" });
  assert.ok(Object.isFrozen(i18n) && Object.isFrozen(i18n.base));
  for (const n of [undefined, null, NaN, 0.5, Infinity, 2 ** 53, "7"]) {
    assert.throws(() => i18n.base.inbox({ ...values, n }), /invalid_message_arguments/);
  }
  assert.throws(() => i18n.base.inbox({ n: 7 }), /invalid_message_arguments/);
  assert.equal((await bundle(project, await readCatalog(directory))).select("zh").title, "后续修改");
});

test("widget structure and user data are prepared once and only displayed fields vary", async t => {
  const { project, directory, write, chinese } = await setup(t);
  await write("zh/account.json", { user: "User" });
  const i18n = await bundle(project, await readCatalog(directory));
  let renders = 0;
  const view = widgets.localize(i18n, text => {
    renders++;
    return {
      text: "Private question",
      actions: [text.action("open", "title", "inbox")],
      page: { type: "form", title: text("page.title", "user"),
        detail: text("page.detail", m => m.inbox({ n: 3, sender: "A" })) },
    };
  });
  assert.equal(renders, 1);
  for (const field of ["__proto__", "page.tilte", "item.id.user", "entry..detail", "action.a.b"]) {
    assert.throws(() => widgets.localize(i18n, text => ({ text: text(field, "title"), actions: [] })),
      /invalid_widget_label/);
  }
  assert.throws(() => widgets.localize(i18n, text => ({ text: text("text", "absent"), actions: [] })),
    /invalid_widget_message/);
  const withdrawn = widgets.localize(i18n, text => ({
    text: "", actions: [],
    items: [{id: "old", text: null, side: "incoming", sender: text("item.old.sender", "user")}],
  }));
  for (const tag of ["en", "zh"]) {
    assert.equal(withdrawn.localizations[tag].labels["item.old.sender"], "User");
  }
  assert.deepEqual(view.actions[0], { id: "open", label: "Mail", icon: "inbox" });
  const rows = widgets.localize(i18n, text => ({
    text: "", actions: [], items: [text.item("mail", "title")],
    navigation: { id: "categories", label: "A", emptyText: "B", selected: null,
      items: [text.entry("inbox", "title")] },
  }));
  assert.deepEqual(rows.items[0], { id: "mail", text: "Mail" });
  assert.deepEqual(rows.navigation.items[0], { id: "inbox", label: "Mail" });
  assert.deepEqual(rows.localizations.zh.labels, { "item.mail": chinese.title, "entry.inbox": chinese.title });
  assert.throws(() => widgets.localize(i18n, text => ({
    text: "", actions: [text.action("open", "title"), text.action("open", "user")],
  })), /conflicting_widget_label/);
  assert.equal(view.page.detail, "3: A · A · {{code}}");
  assert.deepEqual(view.localizations.zh, {
    labels: { "action.open": chinese.title, "page.detail": "{{code}} · A · 3" },
  });
  const plain = widgets.localize({
    get base() { assert.fail("no label read"); },
    overrides() { assert.fail("no translation loaded"); },
  }, () => ({ text: "Only data", actions: [] }));
  assert.deepEqual(plain, { text: "Only data", actions: [] });
});

test("an exact regional default wins over a broader alternative", async t => {
  const { project, directory, write, english } = await setup(t);
  await mkdir(join(directory, "en-GB"));
  await write("manifest.json", { defaultLocale: "en-GB" });
  await write("en-GB/shell.json", { ...english, title: "Post" });
  await write("en-GB/account.json", { user: "User" });
  const i18n = await bundle(project, await readCatalog(directory));
  const labels = i18n.overrides(m => m.title);
  assert.equal(locales.match("en-GB", labels), "Post");
  assert.equal(locales.match("en-US", labels), "Mail");
  const view = widgets.localize(i18n, text => ({ text: text("text", "title"), actions: [] }));
  assert.equal(view.text, "Post");
  assert.deepEqual(locales.match("en-GB", view.localizations), {});
  assert.equal(locales.match("en-US", view.localizations).text, "Mail");
});

test("language directories determine the default and group membership", async t => {
  const { directory, write } = await setup(t);
  assert.equal((await readCatalog(directory)).defaultLocale, "en");
  await rm(join(directory, "en"), { recursive: true });
  assert.equal((await readCatalog(directory)).defaultLocale, "zh");
  await mkdir(join(directory, "fr"));
  await assert.rejects(readCatalog(directory), /defaultLocale/);
  await write("manifest.json", { defaultLocale: "zh" });
  await assert.rejects(readCatalog(directory), /at least one translation group/);
  await write("fr/account.json", { user: "Compte" });
  await assert.rejects(readCatalog(directory), /shell.json: missing translation group/);
  await write("fr/shell.json", { title: "Courrier", inbox: "{n:int} de {sender} · {{code}}" });
  assert.deepEqual(Array.from((await readCatalog(directory)).messages.keys()), ["zh", "fr"]);
  await mkdir(join(directory, "xx_YY"));
  await assert.rejects(readCatalog(directory), /locale directory/);
});

test("concurrent builds refresh generated types once and protect handwritten files", async t => {
  const { directory, write } = await setup(t);
  const catalog = await readCatalog(directory);
  await Promise.all([writeDeclarations(catalog), writeDeclarations(catalog)]);
  const path = join(directory, "messages.d.ts");
  const types = await readFile(path, "utf8");
  assert.match(types, /readonly inbox: \(values: \{ n: number; sender: string \}\) => string/);
  const before = await stat(path);
  await writeDeclarations(catalog);
  assert.equal((await stat(path)).mtimeMs, before.mtimeMs);
  for (const tag of ["en", "zh"]) await write(tag + "/account.json", { address: "Address" });
  await writeDeclarations(await readCatalog(directory));
  assert.match(await readFile(path, "utf8"), /readonly address: string/);
  await assert.rejects(writeDeclarations(catalog), /changed during generation/);
  assert.match(await readFile(path, "utf8"), /readonly address: string/);
  for (const text of ["handwritten", ""]) {
    await write("messages.d.ts", text);
    await assert.rejects(writeDeclarations(catalog), /handwritten/);
    assert.equal(await readFile(path, "utf8"), text);
  }
});

test("removing the final locale retires only declarations owned by the generator", async t => {
  const { directory, write } = await setup(t);
  const path = join(directory, "messages.d.ts");
  const catalog = await readCatalog(directory);
  await writeDeclarations(catalog);
  await assert.rejects(writeDeclarations(undefined, directory), /changed during generation/);
  for (const tag of ["en", "zh"]) await rm(join(directory, tag), { recursive: true });
  const empty = await readCatalog(directory);
  await Promise.all(Array.from({ length: 8 }, () => writeDeclarations(empty, directory)));
  await assert.rejects(stat(path), { code: "ENOENT" });
  await write("messages.d.ts", "handwritten");
  await assert.rejects(writeDeclarations(undefined, directory), /handwritten/);
  assert.equal(await readFile(path, "utf8"), "handwritten");
});

test("a retiring build preserves a newer declaration or handwritten replacement", async t => {
  const { directory } = await setup(t);
  const path = join(directory, "messages.d.ts");
  for (const handwritten of [false, true]) {
    await writeGenerated(path, "old");
    let replacement;
    await assert.rejects(writeGenerated(path, undefined, {
      async verify() {
        if (handwritten) await writeFile(path, "handwritten");
        else await writeGenerated(path, "new");
        replacement = await readFile(path);
        return true;
      },
    }), handwritten ? /handwritten file/ : /changed during generation/);
    assert.deepEqual(await readFile(path), replacement);
  }
});

test("invalid manifests, malformed sources and mismatched parameters fail before compilation", async t => {
  const { directory, write, manifest, chinese } = await setup(t);
  const read = () => readCatalog(directory);
  for (const broken of [
    { ...manifest, unknown: true }, { ...manifest, defaultLocale: "de" }, { ...manifest, domains: [] },
    { ...manifest, domains: ["shell", "shell"] }, { ...manifest, domains: ["../other"] },
    { ...manifest, locales: { en: "English", "zh-cn": "中文" } }, { ...manifest, locales: { en: "" } },
  ]) {
    await write("manifest.json", broken);
    await assert.rejects(read(), /manifest.json/);
  }
  await write("manifest.json", manifest);
  for (const broken of [
    {}, { title: "邮件" }, { ...chinese, another: "extra" }, { ...chinese, title: "\ud800" },
    { ...chinese, title: "x\u202ey" }, { ...chinese, title: 42 }, { ...chinese, title: " " },
    ...["{sender}", "{n:int} {sender}", "{n:int} {sender} {n} {{code}}", "{sender}{n} {{code}}",
      "{sender} {n:int} {{bad}}", "{sender} {n:int} {{code}}}", "{}", "{oops", "{x:bad}"].map(inbox => ({ ...chinese, inbox })),
    '{"title":"a","title":"b"}', Buffer.from([0xff, 0xfe]), { ...chinese, title: "a".repeat(65536) },
  ]) {
    await write("zh/shell.json", broken);
    await assert.rejects(read(), /shell.json/);
  }
  await write("zh/shell.json", chinese);
  await write("en/account.json", { title: "Duplicate" });
  await assert.rejects(read(), /duplicate key/);
  await write("en/account.json", { user: "User" });
  await write("zh/unused.json", {});
  await assert.rejects(read(), /unexpected translation group/);
  await rm(join(directory, "zh/unused.json"));
  await rm(join(directory, "zh/account.json"));
  await symlink(join(directory, "en/account.json"), join(directory, "zh/account.json"));
  await assert.rejects(read());
});
