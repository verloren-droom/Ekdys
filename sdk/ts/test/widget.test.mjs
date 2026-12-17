import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { MAX_JSON_BYTES, parseManifest, WidgetValidationError, parseWidgetSnapshot } from "../dist/ekdys-sdk.js";

const root = new URL("../../../", import.meta.url);
const read = (relative) => readFile(new URL(relative, root), "utf8");
const snapshot = (state = null, text = "", actions = []) => ({ widgetVersion: 1, state, view: { text, actions } });
const parse = (value) => parseWidgetSnapshot(JSON.stringify(value));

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
    if (fixture.valid) assert.doesNotThrow(() => parseWidgetSnapshot(fixture.text), fixture.name);
    else assert.throws(() => parseWidgetSnapshot(fixture.text), WidgetValidationError, fixture.name);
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
  assert.doesNotThrow(() => parseWidgetSnapshot(withState(31)));
  assert.throws(() => parseWidgetSnapshot(withState(32)), WidgetValidationError);
});

test("widget diagnostics are static and omit untrusted data", () => {
  const marker = "untrusted-widget-value";
  for (const source of [`${marker} malformed input`, JSON.stringify(snapshot(null, `${marker}\u0000text`))]) {
    assert.throws(() => parseWidgetSnapshot(source), (error) => {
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
    const manifest = parseManifest(await read(`tests/fixtures/plugins/${directory}/plugin.json`));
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
