import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { createMediaPreview, parseMediaPreview, MediaValidationError } from "../dist/ekdys-sdk.js";

const base = { mediaVersion: 1, record: "media:synthetic", revision: "1", profile: "rgba" };
test("exact media selectors preserve both profiles and the full signed database revision", () => {
  for (const profile of ["rgba", "pcm"]) {
    for (const revision of ["1", "9007199254740993", "9223372036854775807"]) {
      const selected = createMediaPreview("a".repeat(64), revision, profile);
      assert.deepEqual(parseMediaPreview(JSON.stringify(selected)), selected);
      assert.equal(selected.revision, revision);
    }
  }
  const text = JSON.stringify(base);
  assert.deepEqual(parseMediaPreview(text.padEnd(512)), base);
  assert.throws(() => parseMediaPreview(text.padEnd(513)), MediaValidationError);
});

test("selectors reject executable, namespace, path, duplicate and noncanonical selections", () => {
  for (const record of ["", "a".repeat(65), "/tmp/image", "https://example.test/a", "Other", "媒体", null]) {
    assert.throws(() => createMediaPreview(record, "1", "rgba"), { code: "media_plugin_selection_invalid" });
  }
  for (const revision of [0, 1, "", "0", "01", "+1", "1.0", "1e1", " 1", "9223372036854775808", null]) {
    assert.throws(() => createMediaPreview(base.record, revision, "rgba"), MediaValidationError);
  }
  for (const profile of ["video", "RGBA", "", 0, null]) {
    assert.throws(() => createMediaPreview(base.record, "1", profile), MediaValidationError);
  }
  for (const value of [null, [], { ...base, namespace: "user:other" }, { ...base, path: "/tmp/image" },
    { ...base, mediaVersion: 2 }, { ...base, revision: 1 }, { ...base, profile: "latest" },
    { record: base.record, revision: "1", profile: "rgba" }]) {
    assert.throws(() => parseMediaPreview(JSON.stringify(value)), MediaValidationError);
  }
  const text = JSON.stringify(base);
  for (const extra of ['"record":"media:synthetic",', '"rec\\u006frd":"media:synthetic",']) {
    assert.throws(() => parseMediaPreview("{" + extra + text.slice(1)), MediaValidationError);
  }
  let calls = 0;
  const object = { toString() { calls++; return base.record; } };
  assert.throws(() => createMediaPreview(object, "1", "rgba"), MediaValidationError);
  assert.equal(calls, 0);
  assert.deepEqual(parseMediaPreview(text), base);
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
  assert.deepEqual(parseMediaPreview(invoke(request("1", "rgba"))), base);
  assert.deepEqual(parseMediaPreview(invoke(request("9223372036854775807", "pcm"))),
    { ...base, revision: "9223372036854775807", profile: "pcm" });
  assert.throws(() => invoke(request("0", "rgba")));
  assert.deepEqual(parseMediaPreview(invoke(request("2", "pcm"))), { ...base, revision: "2", profile: "pcm" });
});
