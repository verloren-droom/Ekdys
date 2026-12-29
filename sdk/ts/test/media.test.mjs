import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { media, MediaValidationError, widgets, WidgetValidationError } from "../dist/ekdys-sdk.js";

test("local players only declare a valid packaged audio or video resource", t => {
  globalThis.__ekdysResources = { load: assert.fail, size: assert.fail };
  t.after(() => { delete globalThis.__ekdysResources; });
  const parse = value => widgets.parseSnapshot(JSON.stringify({
    widgetVersion: 1, state: null, view: { text: "", actions: [], media: value },
  }));
  for (const resource of ["intro.mp4", "part-1_voice.v2.m4a", "a".repeat(60) + ".mp4"]) {
    assert.deepEqual(media.player(resource), { resource });
    assert.deepEqual(parse(media.player(resource)).view.media, { resource });
  }
  for (const resource of [null, 0, "", "a".repeat(61) + ".m4a", "A.mp4", "intro.MP4", "song.M4A", "clip.mp3",
    "1.mp4", ".mp4", "a..mp4", "intro.mp4\n", "a/b.mp4", "a\\b.mp4", "../clip.m4a", "https://example.test/a.mp4",
    "blob:clip.mp4", "a.mp4?x", "a.mp4#fragment", { resource: "intro.mp4" }]) {
    assert.throws(() => media.player(resource), MediaValidationError);
    assert.throws(() => parse({ resource }), WidgetValidationError);
  }
  assert.throws(() => media.player("intro.mp4", { autoplay: true }), MediaValidationError);
  for (const invalid of [null, [], {}, "intro.mp4", { resource: "intro.mp4", bytes: 1 },
    { resource: "intro.mp4", autoplay: false }, { resource: "intro.mp4", path: "file" }]) {
    assert.throws(() => parse(invalid), WidgetValidationError);
  }
});

test("a player is mutually exclusive with conversation, page and dialog views", () => {
  const parse = view => widgets.parseSnapshot(JSON.stringify({
    widgetVersion: 1, state: null, view: { text: "", actions: [], ...view },
  }));
  for (const view of [
    { layout: "conversation", navigation: { id: "nav", label: "List", emptyText: "Empty", selected: null, items: [] } },
    { page: { type: "form", title: "Details" } },
    { actions: [{ id: "close", label: "Close" }], dialog: { title: "Details", closeAction: "close" } },
  ]) {
    assert.doesNotThrow(() => parse(view));
    assert.throws(() => parse({ ...view, media: media.player("intro.mp4") }), WidgetValidationError);
  }
});

const base = { mediaVersion: 1, record: "media:synthetic", revision: "1", profile: "rgba" };
test("exact media selectors preserve both profiles and the full signed database revision", () => {
  for (const profile of ["rgba", "pcm"]) {
    for (const revision of ["1", "9007199254740993", "9223372036854775807"]) {
      const selected = media.preview({ record: "a".repeat(64), revision, profile });
      assert.deepEqual(media.parsePreview(JSON.stringify(selected)), selected);
      assert.equal(selected.revision, revision);
    }
  }
  const text = JSON.stringify(base);
  assert.deepEqual(media.parsePreview(text.padEnd(512)), base);
  assert.throws(() => media.parsePreview(text.padEnd(513)), MediaValidationError);
});

test("selectors reject executable, namespace, path, duplicate and noncanonical selections", () => {
  for (const record of ["", "a".repeat(65), "/tmp/image", "https://example.test/a", "Other", "媒体", null]) {
    assert.throws(() => media.preview({ record, revision: "1", profile: "rgba" }), { code: "media_plugin_selection_invalid" });
  }
  for (const revision of [0, 1, "", "0", "01", "+1", "1.0", "1e1", " 1", "9223372036854775808", null]) {
    assert.throws(() => media.preview({ record: base.record, revision, profile: "rgba" }), MediaValidationError);
  }
  for (const profile of ["video", "RGBA", "", 0, null]) {
    assert.throws(() => media.preview({ record: base.record, revision: "1", profile }), MediaValidationError);
  }
  for (const value of [null, [], { ...base, namespace: "user:other" }, { ...base, path: "/tmp/image" },
    { ...base, mediaVersion: 2 }, { ...base, revision: 1 }, { ...base, profile: "latest" },
    { record: base.record, revision: "1", profile: "rgba" }]) {
    assert.throws(() => media.parsePreview(JSON.stringify(value)), MediaValidationError);
  }
  const text = JSON.stringify(base);
  for (const extra of ['"record":"media:synthetic",', '"rec\\u006frd":"media:synthetic",']) {
    assert.throws(() => media.parsePreview("{" + extra + text.slice(1)), MediaValidationError);
  }
  let calls = 0;
  const object = { toString() { calls++; return base.record; } };
  assert.throws(() => media.preview({ record: object, revision: "1", profile: "rgba" }), MediaValidationError);
  assert.equal(calls, 0);
  assert.deepEqual(media.parsePreview(text), base);
});

test("bundled server fixture selects a record without exposing bytes or authority", async () => {
  const source = await readFile(new URL("../../../tests/fixtures/plugins/media-ts/plugin.js", import.meta.url), "utf8");
  const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
  new vm.Script(source).runInContext(context, { timeout: 100 });
  const invoke = value => {
    context.input = value;
    return new vm.Script("JSON.stringify(handle(input))").runInContext(context, { timeout: 100 });
  };
  const initialized = JSON.parse(invoke({ eventVersion: 1, state: null, event: null }));
  assert.equal(initialized.view.input.id, "preview");
  assert.equal(initialized.state, null);
  const request = (revision, profile) => ({ dataVersion: 1, state: null,
    request: { id: 1, source: "subject:1", action: "preview", value: JSON.stringify({ revision, profile }) } });
  assert.deepEqual(media.parsePreview(invoke(request("1", "rgba"))), base);
  assert.deepEqual(media.parsePreview(invoke(request("9223372036854775807", "pcm"))),
    { ...base, revision: "9223372036854775807", profile: "pcm" });
  assert.throws(() => invoke(request("0", "rgba")));
  assert.deepEqual(media.parsePreview(invoke(request("2", "pcm"))), { ...base, revision: "2", profile: "pcm" });
});
