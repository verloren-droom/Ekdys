import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { CAPABILITIES, parseJsonValue, parseManifest, resources, utf8Bytes, validUnicode, ValidationError } from "../dist/ekdys-sdk.js";

test("UTF-8 byte counting and strict Unicode checks are independent", () => {
  for (const value of ["", "abc", "é", "中文", "🧩", "中文 🧩 \\ \""]) {
    assert.equal(utf8Bytes(value), Buffer.byteLength(value));
    assert.equal(validUnicode(value), true);
  }
  for (const value of ["\ud800", "\udc00", "a\ud800b"]) {
    assert.equal(utf8Bytes(value), Buffer.byteLength(value));
    assert.equal(validUnicode(value), false);
  }
});

test("JSON key scanning respects escaped quotes, backslashes and body delimiters", () => {
  const body = 'a'.repeat(16384) + '\\"},"nested":{"key":"value"}\\\\';
  for (const key of ['plain', 'quote"', 'slash\\', 'slash\\"quote', '中文']) {
    const text = JSON.stringify({ [key]: body, nested: [{ value: body }] });
    assert.deepEqual(parseJsonValue(text), JSON.parse(text));
    const duplicate = `{${JSON.stringify(key)}:0,${JSON.stringify(key)}:1}`;
    assert.throws(() => parseJsonValue(duplicate), ValidationError);
  }
  assert.throws(() => parseJsonValue('{"key":0,"k\\u0065y":1}'), ValidationError);
  assert.throws(() => parseJsonValue('{"x":"\\ud800"}'), ValidationError);
});

const root = new URL("../../../", import.meta.url);
const read = (relative) => readFile(new URL(relative, root), "utf8");
const manifest = await read("tests/fixtures/plugins/probe-js/plugin.json");

test("package resources retain exact declarations and the SDK calls the current host", (context) => {
  const asset = { name: "logo.png", bytes: 4, sha256: "f".repeat(64) };
  const parse = (resources) => parseManifest(JSON.stringify({ ...JSON.parse(manifest), resources }));
  assert.deepEqual(parse([asset]).resources, [asset]);
  assert.throws(() => parse([asset, asset]), ValidationError);
  assert.throws(() => parse([{ ...asset, name: "../logo.png" }]), ValidationError);
  assert.throws(() => parse([{ ...asset, bytes: 4 * 1024 * 1024 + 1 }]), ValidationError);
  assert.equal(resources.readBytes("logo.png"), null);
  globalThis.__ekdysResources = {
    readBytes: (name) => name === "logo.png" ? new Uint8Array([1, 2, 3, 4]) : null,
    readText: (name) => name === "labels.json" ? '{"title":"Example"}' : null,
  };
  context.after(() => { delete globalThis.__ekdysResources; });
  assert.deepEqual(resources.readBytes("logo.png"), new Uint8Array([1, 2, 3, 4]));
  assert.equal(resources.readText("labels.json"), '{"title":"Example"}');
  assert.equal(resources.readText("missing.txt"), null);
});

test("the SDK accepts valid JavaScript manifests from the shared host fixtures", async () => {
  const cases = JSON.parse(await read("tests/fixtures/plugin-manifests.json"));
  const covered = new Set(cases.filter(item => item.valid)
    .flatMap(item => item.manifest.permissions.map(p => p.capability)));
  assert.deepEqual([...covered].sort(), [...CAPABILITIES].sort());
  for (const fixture of cases) {
    const run = () => parseManifest(JSON.stringify(fixture.manifest));
    if (fixture.valid && fixture.manifest.main === "plugin.js") {
      const parsed = run();
      assert.equal(parsed.author, fixture.manifest.author, fixture.name);
      assert.equal(parsed.description, fixture.manifest.description, fixture.name);
      assert.equal(parsed.repository, fixture.manifest.repository, fixture.name);
    } else assert.throws(run, ValidationError, fixture.name);
  }
});

test("shared raw JSON fixtures preserve payload values and reject ambiguous text", async () => {
  const cases = JSON.parse(await read("tests/fixtures/json-text.json"));
  assert.ok(cases.length > 0);
  for (const fixture of cases) {
    assert.ok(fixture.kind === "payload" || fixture.kind === "manifest", fixture.name);
    const parse = fixture.kind === "manifest" ? parseManifest : parseJsonValue;
    if (fixture.valid) {
      const actual = parse(fixture.text);
      if (Object.hasOwn(fixture, "expected")) assert.deepEqual(actual, fixture.expected, fixture.name);
    } else {
      assert.throws(() => parse(fixture.text), (error) => {
        assert.ok(error instanceof ValidationError, fixture.name);
        assert.equal(error.code, fixture.kind === "manifest" ? "invalid_manifest" : "invalid_json", fixture.name);
        return true;
      });
    }
  }
});

test("manifest parser rejects malformed, oversized, unknown, and duplicate requests", () => {
  assert.throws(() => parseManifest("{"), ValidationError);
  assert.throws(() => parseManifest('"' + "a".repeat(16_384) + '"'), ValidationError);
  const value = JSON.parse(manifest);
  assert.equal(parseManifest(manifest).permissions[0].required, true);
  assert.throws(() => parseManifest(JSON.stringify({ ...value, confirmed: true })), ValidationError);
  assert.throws(() => parseManifest(JSON.stringify({ ...value, permissions: [value.permissions[0], value.permissions[0]] })), ValidationError);
  assert.throws(() => parseManifest(manifest.replace('"formatVersion": 1', '"formatVersion": 1, "formatVersion": 1')), ValidationError);
  assert.throws(() => parseManifest(manifest.replace('"name":', '"\\u006eame":"dev.ekdys.other", "name":')), ValidationError);
  assert.throws(() => parseManifest(manifest.replace('"scope": "self"', '"scope": "self", "scope": "self"')), ValidationError);
});

test("manifest dependencies preserve omission and accept bounded required and optional declarations", () => {
  const value = JSON.parse(manifest);
  assert.equal(Object.hasOwn(parseManifest(manifest), "dependencies"), false);
  assert.deepEqual(parseManifest(JSON.stringify({ ...value, dependencies: [] })), {
    ...value, dependencies: [],
  });
  const dependencies = Array.from({ length: 8 }, (_, index) => ({
    name: `dev.ekdys.provider-${index}`,
    version: "0.1.1",
    required: index % 2 === 0,
  }));
  assert.deepEqual(parseManifest(JSON.stringify({ ...value, dependencies })), {
    ...value, dependencies,
  });
});

test("manifest dependencies reject invalid shapes, identities, versions and duplicate declarations", () => {
  const value = JSON.parse(manifest);
  const dependency = { name: "dev.ekdys.provider", version: "0.1.1", required: true };
  for (const dependencies of [
    null, {}, true, "dev.ekdys.provider", [null], [[]], ["dev.ekdys.provider"],
    Array.from({ length: 9 }, (_, index) => ({ ...dependency, name: `dev.ekdys.provider-${index}` })),
    [{ ...dependency, name: value.name }],
    [dependency, { ...dependency, required: false }],
    [{ ...dependency, name: "dev.Upper" }],
    [{ ...dependency, name: "provider" }],
    [{ ...dependency, name: "dev." + "a".repeat(93) }],
    [{ ...dependency, name: "dev.provider\ud800" }],
    [{ ...dependency, version: "^0.1.1" }],
    [{ ...dependency, version: "0.02.0" }],
    [{ ...dependency, required: "true" }],
    [{ name: dependency.name, version: dependency.version }],
    [{ name: dependency.name, required: true }],
    [{ version: dependency.version, required: true }],
    [{ ...dependency, target: "server" }],
  ]) {
    assert.throws(() => parseManifest(JSON.stringify({ ...value, dependencies })), error => {
      assert.ok(error instanceof ValidationError);
      assert.equal(error.code, "invalid_manifest");
      return true;
    });
  }
});

test("manifest and exact dependency versions are independent of the SDK version", () => {
  const value = JSON.parse(manifest);
  const next = { ...value, version: "2.10.3", dependencies: [
    { name: "dev.ekdys.provider", version: "1.0.0", required: true },
  ] };
  assert.deepEqual(parseManifest(JSON.stringify(next)), next);
  for (const version of ["02.10.3", "2.10.3\n", "2.10", "v2.10.3", "2.10.3-beta"]) {
    assert.throws(() => parseManifest(JSON.stringify({ ...next, version })), ValidationError);
  }
});

test("manifest dependency JSON rejects ambiguous keys before normalization", () => {
  const value = JSON.parse(manifest);
  const prefix = JSON.stringify(value).slice(0, -1);
  const dependency = '{"name":"dev.ekdys.provider","version":"0.1.1","required":true}';
  for (const text of [
    `${prefix},"dependencies":[],"dependencies":[${dependency}]}`,
    `${prefix},"dependencies":[${dependency.replace('"name":', '"\\u006eame":"dev.ekdys.other","name":')}]}`,
    `${prefix},"dependencies":[${dependency.replace('"required":true', '"required":false,"required":true')}]}`,
  ]) {
    assert.throws(() => parseManifest(text), ValidationError);
  }
});

test("purpose limits count UTF-8 bytes and reject controls without exposing the value", () => {
  const value = JSON.parse(manifest);
  value.permissions[0].purpose = "字".repeat(85);
  assert.doesNotThrow(() => parseManifest(JSON.stringify(value)));
  value.permissions[0].purpose += "字";
  assert.throws(() => parseManifest(JSON.stringify(value)), ValidationError);
  value.permissions[0].purpose = "secret\u0085value";
  assert.throws(() => parseManifest(JSON.stringify(value)), (error) => {
    assert.equal(error.code, "invalid_manifest");
    assert.ok(!error.message.includes("secret"));
    return true;
  });
  value.permissions[0].purpose = "\ud800";
  assert.throws(() => parseManifest(JSON.stringify(value)), ValidationError);
  value.permissions[0].purpose = " \ufeff ";
  assert.throws(() => parseManifest(JSON.stringify(value)), ValidationError);
});

test("payload parser rejects unsafe integers, nonfinite numbers, malformed and oversized JSON", () => {
  assert.deepEqual(parseJsonValue('{"value":[null,true,"中文",1.25,9007199254740991]}'), {
    value: [null, true, "中文", 1.25, Number.MAX_SAFE_INTEGER],
  });
  for (const value of ["9007199254740992", "-9007199254740992", "1e400", "NaN", "{", '"' + "字".repeat(22_000) + '"', '"\\ud800"', '{"\\ud800":null}']) {
    assert.throws(() => parseJsonValue(value), ValidationError);
  }
});

test("payload depth includes object and array containers with scalar depth zero", () => {
  assert.doesNotThrow(() => parseJsonValue("[".repeat(32) + "null" + "]".repeat(32)));
  assert.throws(() => parseJsonValue("[".repeat(33) + "null" + "]".repeat(33)), ValidationError);
  assert.doesNotThrow(() => parseJsonValue('{"a":'.repeat(32) + "null" + "}".repeat(32)));
  assert.throws(() => parseJsonValue('{"a":'.repeat(33) + "null" + "}".repeat(33)), ValidationError);
});

test("pure JS and compiled TS probes share the same bounded JSON behavior", async () => {
  const inputs = [null, true, 42, "中文", [1, { value: "probe" }], { nested: { empty: [] } }];
  for (const directory of ["probe-js", "probe-ts"]) {
    const source = await read(`tests/fixtures/plugins/${directory}/plugin.js`);
    assert.doesNotMatch(source, /\b(?:import|export)\s*(?:\{|\*|default|["'])/u);
    const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
    new vm.Script(source).runInContext(context, { timeout: 100 });
    for (const input of inputs) {
      context.input = input;
      const actual = new vm.Script("JSON.stringify(globalThis.handle(input))").runInContext(context, { timeout: 100 });
      assert.deepEqual(JSON.parse(actual), { capability: "host.echo", payload: input });
    }
  }
});
