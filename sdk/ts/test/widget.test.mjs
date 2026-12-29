import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { attachments, MAX_JSON_BYTES, plugins, WidgetValidationError, widgets } from "../dist/ekdys-sdk.js";

const root = new URL("../../../", import.meta.url);
const read = (relative) => readFile(new URL(relative, root), "utf8");
const snapshot = (state = null, text = "", actions = []) => ({ widgetVersion: 1, state, view: { text, actions } });
const parse = (value) => widgets.parseSnapshot(JSON.stringify(value));

test("attachment items expose only validated display metadata", () => {
  const file = { bytes: 4609, sha256: "b".repeat(64) };
  const item = { attachmentBytes: file.bytes, attachmentSha256: file.sha256 };
  const view = value => parse({ ...snapshot(), view: {
    text: "", actions: [], layout: "conversation",
    navigation: { id: "nav", label: "Chats", emptyText: "Empty", selected: "chat", items: [{ id: "chat", label: "Chat" }] },
    input: { id: "message", label: "Send", maxBytes: 100 },
    attachments: { send: "upload", read: "open", label: "Open", maxBytes: null, maxCount: 1, formats: ["mp4"] },
    items: [{ id: "one", side: "incoming", text: "File", ...value }],
  } });
  assert.deepEqual(attachments.item(file), item);
  const display = attachments.item({ ...file, name: "演示.mp4", slot: 12, batchSlot: 11, paged: true });
  assert.deepEqual(display, { ...item, attachmentName: "演示.mp4" });
  assert.doesNotThrow(() => view(display));
  for (const invalid of [{ bytes: 0 }, { bytes: 1.5 }, { sha256: "a".repeat(63) }, { sha256: "A".repeat(64) },
    { name: " a" }, { name: "file/clip" }, { name: ".hidden" }, { name: "a".repeat(65) }]) {
    const data = { ...file, ...invalid };
    assert.throws(() => attachments.item(data), /invalid_attachment_item/u);
    assert.throws(() => view({ attachmentBytes: data.bytes, attachmentSha256: data.sha256,
      attachmentName: data.name }), WidgetValidationError);
  }
  for (const invalid of [{ attachmentBytes: 1 }, { attachmentName: "x" }, { attachmentSha256: file.sha256 }]) {
    assert.throws(() => view(invalid), WidgetValidationError);
  }
});

test("one worker owns one handler and rejects asynchronous widget results", t => {
  t.after(() => { delete globalThis.handle; });
  widgets.register(async () => ({ state: null, view: { text: "", actions: [] } }));
  const first = globalThis.handle;
  assert.throws(() => first({ widgetVersion: 1 }), /invalid_widget_output/u);
  assert.throws(() => plugins.register(() => null), /duplicate_plugin_handler/u);
  assert.throws(() => widgets.register(() => null), /duplicate_plugin_handler/u);
  assert.equal(globalThis.handle, first);
});

test("attachment page operations agree on full pages, explicit strides and the tail", () => {
  const full = "A".repeat(1536);
  const bytes = 8 * 1152 + 1;
  for (const options of [{}, { pageParts: 4 }]) {
    const stride = options.pageParts ?? 8;
    for (let part = 0; part <= 8; part += stride) {
      const position = { bytes, part, ...options };
      const parts = part === 8 ? ["AQ=="] : Array(stride).fill(full);
      const page = attachments.splitPage(parts.join(""), position);
      assert.deepEqual(page, parts);
      assert.deepEqual(attachments.validatePage(page, position), parts);
      const text = JSON.stringify({ generation: 1, parts: page });
      assert.deepEqual(attachments.parsePage(text, { ...position, generation: 1 }), parts);
    }
  }
  const wrong = { bytes, part: 0, pageParts: 3 };
  assert.equal(attachments.splitPage(full.repeat(8), wrong), null);
  assert.throws(() => attachments.validatePage([], wrong), /invalid_attachment_page/u);
});

test("attachment pages check positions even for empty and sparse parts", () => {
  const position = { bytes: 1, part: 0 };
  const data = ["AQ=="];
  assert.deepEqual(attachments.splitPage(data[0], position), data);
  assert.deepEqual(attachments.validatePage([], position), []);
  assert.deepEqual(attachments.parsePage('{"generation":1,"parts":["AQ=="]}', { ...position, generation: 1 }), data);
  assert.deepEqual(attachments.parsePage('{"generation":1,"parts":["AQ=="]}', { ...position, generation: 2 }), []);
  assert.throws(() => attachments.validatePage(new Array(1), position), /invalid_attachment_page/u);
  for (const invalid of [{ bytes: NaN }, { bytes: 0 }, { part: -1 }, { part: 1 }, { part: 0.1 }]) {
    const options = { ...position, ...invalid };
    assert.equal(attachments.splitPage("", options), null);
    assert.throws(() => attachments.validatePage([], options), /invalid_attachment_page/u);
  }
});

test("background access is never a device operation", () => {
  const action = { id: "run", label: "Run", device: "client.background.run" };
  assert.throws(() => parse(snapshot(null, "", [action])), WidgetValidationError);
});

test("shortcut menu accepts only distinct declared actions", () => {
  const value = snapshot(null, "", [{ id: "refresh", label: "Refresh" }]);
  value.view.shortcutActions = ["refresh"];
  assert.deepEqual(parse(value).view.shortcutActions, ["refresh"]);
  for (const invalid of [null, [], ["missing"], ["refresh", "refresh"]]) {
    value.view.shortcutActions = invalid;
    assert.throws(() => parse(value), WidgetValidationError);
  }
});

test("widget raw fixtures agree with the SDK validator", async () => {
  const fixtures = JSON.parse(await read("tests/fixtures/widgets.json"));
  assert.ok(fixtures.length > 0);
  for (const fixture of fixtures) {
    if (fixture.valid) assert.doesNotThrow(() => widgets.parseSnapshot(fixture.text), fixture.name);
    else assert.throws(() => widgets.parseSnapshot(fixture.text), WidgetValidationError, fixture.name);
  }
});

test("settings accept only bounded boolean controls with separate action identifiers", () => {
  const setting = { id: "compact", label: "Compact layout", enabled: false };
  const view = { ...snapshot().view, settings: [setting] };
  assert.deepEqual(parse({ ...snapshot(), view }).view.settings, [setting]);
  for (const invalid of [
    { ...view, settings: null },
    { ...view, settings: [setting, setting] },
    { ...view, settings: [{ ...setting, enabled: "false" }] },
    { ...view, settings: [{ ...setting, url: "https://example.test" }] },
    { ...view, actions: [{ id: "compact", label: "Action" }] },
    { ...view, input: { id: "compact", label: "Input", maxBytes: 16 } },
    { ...view, navigation: { id: "compact", label: "View", emptyText: "Empty", selected: null, items: [] } },
  ]) {
    assert.throws(() => parse({ ...snapshot(), view: invalid }), WidgetValidationError);
  }
});

test("widget text and action limits count UTF-8 bytes exactly", () => {
  assert.doesNotThrow(() => parse(snapshot(null, "😀".repeat(1024))));
  assert.throws(() => parse(snapshot(null, "😀".repeat(1024) + "a")), WidgetValidationError);
  assert.doesNotThrow(() => parse(snapshot(null, "", [{ id: "a".repeat(32), label: "😀".repeat(32) }])));
  assert.throws(() => parse(snapshot(null, "", [{ id: "a", label: "😀".repeat(32) + "a" }])), WidgetValidationError);
  const actions = Array.from({ length: 10 }, (_, index) => ({ id: `a${index}`, label: `Action ${index}` }));
  assert.doesNotThrow(() => parse(snapshot(null, "", actions)));
  assert.throws(() => parse(snapshot(null, "", [...actions, { id: "a10", label: "Eleventh" }])), WidgetValidationError);
  for (const code of [...Array(32).keys(), ...Array.from({ length: 33 }, (_, index) => 0x7f + index)]) {
    assert.throws(() => parse(snapshot(null, String.fromCodePoint(code))), WidgetValidationError);
    assert.throws(() => parse(snapshot(null, "", [{ id: "a", label: `a${String.fromCodePoint(code)}` }])), WidgetValidationError);
  }
});

test("widget total JSON and depth budgets include the snapshot envelope", () => {
  const empty = snapshot("");
  const exact = snapshot("x".repeat(MAX_JSON_BYTES - Buffer.byteLength(JSON.stringify(empty))));
  assert.equal(Buffer.byteLength(JSON.stringify(exact)), MAX_JSON_BYTES);
  assert.doesNotThrow(() => parse(exact));
  exact.state += "x";
  assert.throws(() => parse(exact), WidgetValidationError);
  const nested = (depth) => "[".repeat(depth) + "null" + "]".repeat(depth);
  const withState = (depth) => JSON.stringify(snapshot()).replace('"state":null', `"state":${nested(depth)}`);
  assert.doesNotThrow(() => widgets.parseSnapshot(withState(31)));
  assert.throws(() => widgets.parseSnapshot(withState(32)), WidgetValidationError);
});

test("widget diagnostics are static and omit untrusted data", () => {
  const marker = "untrusted-widget-value";
  for (const source of [`${marker} malformed input`, JSON.stringify(snapshot(null, `${marker}\u0000text`))]) {
    assert.throws(() => widgets.parseSnapshot(source), (error) => {
      assert.ok(error instanceof WidgetValidationError);
      assert.equal(error.code, "invalid_widget");
      assert.equal(error.message, "invalid_widget");
      assert.ok(!error.stack.includes(marker));
      return true;
    });
  }
});

test("JS and compiled TS widgets produce the same mount and action transitions", async () => {
  const states = [];
  for (const directory of ["widget-js", "widget-ts"]) {
    const source = await read(`tests/fixtures/plugins/${directory}/plugin.js`);
    const manifest = plugins.parseManifest(await read(`tests/fixtures/plugins/${directory}/plugin.json`));
    assert.equal(manifest.name, "dev.ekdys.widget");
    assert.deepEqual(manifest.permissions.map(({ capability, scope, required }) => ({ capability, scope, required })), [
      { capability: "host.echo", scope: "self", required: true },
    ]);
    assert.doesNotMatch(source, /\b(?:import|export)\s*(?:\{|\*|default|["'])/u);
    const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
    new vm.Script(source).runInContext(context, { timeout: 100 });
    const invoke = (state, event) => {
      context.input = { widgetVersion: 1, state, event, granted: [] };
      const action = JSON.parse(new vm.Script("JSON.stringify(globalThis.handle(input))").runInContext(context, { timeout: 100 }));
      assert.equal(action.capability, "host.echo");
      return parse(action.payload);
    };
    const mounted = invoke(null, null);
    const first = invoke(mounted.state, { action: "increment" });
    assert.deepEqual(invoke(first.state, null), first);
    assert.throws(() => invoke({ count: -1 }, null));
    const second = invoke(first.state, { action: "increment" });
    const reset = invoke(second.state, { action: "reset" });
    assert.deepEqual([mounted, first, second, reset].map(({ state }) => state), [{ count: 0 }, { count: 1 }, { count: 2 }, { count: 0 }]);
    assert.throws(() => invoke(reset.state, { action: "unknown" }));
    assert.throws(() => invoke({ count: Number.MAX_SAFE_INTEGER }, { action: "increment" }));
    assert.deepEqual(invoke({ count: Number.MAX_SAFE_INTEGER }, { action: "reset" }).state, { count: 0 });
    assert.throws(() => invoke({ count: -1 }, { action: "increment" }));
    states.push([mounted, first, second, reset]);
  }
  assert.deepEqual(states[0], states[1]);
});
