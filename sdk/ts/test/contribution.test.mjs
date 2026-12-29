import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import test from "node:test";
import * as sdk from "../dist/ekdys-sdk.js";
import { MAX_CONTRIBUTIONS, ValidationError, events, plugins } from "../dist/ekdys-sdk.js";

const manifestFields = { formatVersion: 1, version: "0.1.1",
  apiVersion: 1, target: "server", main: "plugin.js" };
const sourceId = "dev.example.source";
const sourceScope = `app:${sourceId}/main`;
const contribution = { type: "event.subscription", id: "handle-event", topic: "message" };
const base = {
  ...manifestFields, name: "dev.example.listener",
  dependencies: [{ name: sourceId, version: manifestFields.version, required: true }],
  permissions: ["host.event.subscribe", "host.event.read", "host.app.invoke"].map(capability => ({
    capability, scope: sourceScope, purpose: "Process a synthetic event", required: true,
  })),
  contributions: [contribution],
};
const declaration = contributions => JSON.stringify({ ...base, contributions });
const event = topic => ({
  eventVersion: 1, state: null,
  event: { id: 1, source: sourceId, actor: "subject:alpha", object: "main",
    topic, depth: 0, causation: null, payload: { text: "synthetic message" } },
});

test("the SDK exposes a single entry with focused capability modules", async () => {
  const { runtimeFiles } = await import("../build-tools.mjs");
  const expected = ["ekdys-plugin.mjs", "ekdys-sdk.d.ts", "ekdys-sdk.js", ...runtimeFiles.map(file => file.slice(5))];
  assert.deepEqual((await readdir(new URL("../dist/", import.meta.url))).sort(), expected.sort());
  for (const group of ["widgets", "events", "peers", "clipboard", "media", "storage", "plugins", "resources", "locales", "attachments"]) {
    assert.equal(typeof sdk[group], "object", group);
  }
  for (const name of ["validateContributions", "hasExactFields", "shortIdentifier"]) {
    assert.equal(Object.hasOwn(sdk, name), false, name);
  }
});

test("plugin API exports require exact schemas and the caller binds a selected operation", () => {
  const providerId = "dev.example.records";
  const scope = `api:${providerId}/metadata/1/title`;
  const exported = { type: "api.export", api: "metadata", version: 1, operation: "title",
    input: [{ name: "id", maxBytes: 32 }], output: [{ name: "label", maxBytes: 80 }] };
  const provider = { ...manifestFields, name: providerId,
    permissions: [
      { capability: "host.app.handle", scope: "self", purpose: "Handle selected records", required: true },
      { capability: "host.storage.read", scope: "self", purpose: "Read selected records", required: false },
    ],
    contributions: [exported, { ...exported, operation: "description" }] };
  const consumer = { ...manifestFields, name: "dev.example.reader",
    permissions: [{ capability: "host.app.invoke", scope, purpose: "Read a record title", required: true }],
    dependencies: [{ name: providerId, version: manifestFields.version, required: true }] };
  const encode = manifest => plugins.parseManifest(JSON.stringify(manifest));
  assert.deepEqual(encode(provider).contributions, provider.contributions);
  assert.deepEqual(encode(consumer).dependencies, consumer.dependencies);
  for (const invalid of [
    { ...exported, input: [exported.input[0], exported.input[0]] },
    { ...exported, version: 2 },
    { ...exported, output: [{ name: "label", maxBytes: 129 }] },
    { ...exported, output: [{ name: "label", maxBytes: 3.5 }] },
    { ...exported, output: [{ name: "label", maxBytes: 80, optional: true }] },
  ]) {
    assert.throws(() => encode({ ...provider, contributions: [invalid] }), ValidationError);
  }
  assert.throws(() => encode({ ...provider, contributions: [exported, exported] }), ValidationError);
  assert.throws(() => encode({ ...provider, permissions: provider.permissions.slice(0, 1) }), ValidationError);
  assert.throws(() => encode({ ...consumer, dependencies: [] }), ValidationError);
  const selection = { consumer: consumer.name, scope, input: { id: "sample" } };
  assert.equal(plugins.request(selection), "api " + JSON.stringify(selection));
  let reads = 0;
  for (const invalid of [
    { ...selection, subject: "admin" },
    { ...selection, get input() { reads++; return selection.input; } },
    { ...selection, input: { get id() { reads++; return "hidden"; } } },
  ]) assert.throws(() => plugins.request(invalid), /invalid_plugin_api_input/u);
  assert.equal(reads, 0);
  assert.throws(() => plugins.request({ ...selection, scope: selection.scope.replace("/1/", "/2/") }));
  for (const id of ["\u200b", "\ud800", "\udc00", "a\ud800b"]) {
    assert.throws(() => plugins.request({ ...selection, input: { id } }), /invalid_plugin_api_input/u);
  }
  const unicode = { ...selection, input: { id: "🧩" } };
  assert.equal(plugins.request(unicode), "api " + JSON.stringify(unicode));
});

test("cross-app event permissions require an exact app scope and app handling requires self", () => {
  const [permission] = base.permissions;
  const validate = scope => plugins.parseManifest(JSON.stringify({
    ...base, permissions: [{ ...permission, scope }], contributions: [],
  }));
  assert.equal(validate(sourceScope).permissions[0].scope, sourceScope);
  for (const scope of ["self", "app:*", `app:${sourceId}`, `app:${sourceId}/other`, "app:Upper.source/main"]) {
    assert.throws(() => validate(scope), ValidationError);
  }
  const app = scope => plugins.parseManifest(JSON.stringify({
    ...manifestFields, name: sourceId,
    permissions: [{ capability: "host.app.handle", scope, purpose: "Handle synthetic input", required: true }],
  }));
  assert.equal(app("self").permissions[0].scope, "self");
  assert.throws(() => app(sourceScope), ValidationError);
});

test("bounded subscription declarations preserve omission and validate their exact shared authorization scope", () => {
  const omitted = { ...base };
  delete omitted.contributions;
  assert.equal(Object.hasOwn(plugins.parseManifest(JSON.stringify(omitted)), "contributions"), false);
  assert.deepEqual(plugins.parseManifest(declaration([])).contributions, []);
  const maximum = Array.from({ length: MAX_CONTRIBUTIONS }, (_, index) => ({
    ...contribution, id: `handler-${index}`, topic: `topic-${index}`,
  }));
  assert.deepEqual(plugins.parseManifest(declaration(maximum)).contributions, maximum);
  for (const contributions of [
    null, {}, true, "message", [null], [[]], ["message"],
    [...maximum, { ...contribution, id: "handler-over", topic: "topic-over" }],
    [contribution, { ...contribution, topic: "other" }],
    [contribution, { ...contribution, id: "other" }],
    [{ ...contribution, type: "event.*" }],
    [{ ...contribution, topic: "*" }],
    [{ ...contribution, id: "a".repeat(33) }],
    [{ ...contribution, topic: "a".repeat(33) }],
    [{ ...contribution, topic: "Upper" }],
    [{ ...contribution, id: "invalid\ud800" }],
    [{ type: contribution.type, id: contribution.id }],
    [{ ...contribution, scope: "app:dev.ekdys.other/main" }],
  ]) {
    assert.throws(() => plugins.parseManifest(declaration(contributions)), error => {
      assert.ok(error instanceof ValidationError);
      assert.equal(error.code, "invalid_manifest");
      return true;
    });
  }
  for (const capability of ["host.event.subscribe", "host.event.read", "host.app.invoke"]) {
    const permissions = base.permissions.filter(permission => permission.capability !== capability);
    assert.throws(() => plugins.parseManifest(JSON.stringify({ ...base, permissions, contributions: [contribution] })), ValidationError);
    const mixedScopes = base.permissions.map(permission => permission.capability === capability
      ? { ...permission, scope: "app:dev.ekdys.other/main" } : permission);
    assert.throws(() => plugins.parseManifest(JSON.stringify({ ...base, permissions: mixedScopes, contributions: [contribution] })), ValidationError);
  }
  // An empty declaration does not request subscription capabilities or imply a wildcard.
  assert.deepEqual(plugins.parseManifest(JSON.stringify({ ...base, permissions: [], contributions: [] })).contributions, []);
  const serialized = declaration([contribution]);
  assert.throws(() => plugins.parseManifest(serialized.replace('"type":"event.subscription"',
    '"type":"event.subscription","type":"event.subscription"')), ValidationError);
});

// Each registration below models a fresh worker.
function extension(subscriptions) {
  try {
    events.register(...subscriptions);
    return globalThis.handle;
  } finally {
    delete globalThis.handle;
  }
}

test("extension composition dispatches one exact topic and snapshots registrations without ambient authority", () => {
  const observed = [];
  const registrations = [
    { id: "first", topic: "message", handle: input => {
      observed.push(input);
      return { action: "send", value: "synthetic response" };
    } },
    { id: "second", topic: "notice", handle: input => {
      observed.push(input);
      return null;
    } },
  ];
  const handler = extension(registrations);
  registrations[0].topic = "changed";
  registrations[0].handle = () => { throw new Error("mutated registration"); };
  const message = event("message");
  assert.deepEqual(handler(message), {
    eventVersion: 1, invocation: { action: "send", value: "synthetic response" },
  });
  assert.equal(observed[0], message.event);
  assert.deepEqual(handler(event("notice")), { eventVersion: 1, invocation: null });
  assert.deepEqual(handler(event("unmatched")), { eventVersion: 1, invocation: null });
  assert.equal(observed.length, 2);
  assert.deepEqual(extension([])(event("message")), { eventVersion: 1, invocation: null });
  for (const input of [
    null, {}, { ...message, eventVersion: 2 }, { ...message, state: {} },
    { ...message, event: null }, { ...message, event: [] },
    { ...message, event: { ...message.event, object: "other" } },
    { ...message, event: { ...message.event, depth: 1 } },
    { ...message, event: { ...message.event, topic: "*" } },
  ]) assert.throws(() => handler(input), /^Error: invalid_extension_event$/u);
  assert.equal(observed.length, 2);
});

test("extension registrations validate and retain exactly the fields they read", () => {
  const reads = [];
  const handler = extension([{
    get id() { reads.push("id"); return "first"; },
    get topic() { reads.push("topic"); return "message"; },
    get handle() { reads.push("handle"); return () => ({ action: "send", value: "received" }); },
  }]);
  assert.deepEqual(handler(event("message")).invocation, { action: "send", value: "received" });
  assert.deepEqual(reads.sort(), ["handle", "id", "topic"]);
});

test("extension registration conflicts and callback failures remain explicit", () => {
  const registration = { id: "first", topic: "message", handle: () => null };
  for (const registrations of [
    [null], [{}], [{ ...registration, handle: null }],
    [{ ...registration, topic: "Invalid" }], [{ ...registration, id: "x".repeat(33) }],
    [{ ...registration, extra: true }],
    [registration, { ...registration, topic: "notice" }],
    [registration, { ...registration, id: "second" }],
    Array.from({ length: MAX_CONTRIBUTIONS + 1 }, (_, index) => ({
      ...registration, id: `handler-${index}`, topic: `topic-${index}`,
    })),
  ]) assert.throws(() => extension(registrations), /^Error: invalid_extension_registration$/u);
  const asynchronous = extension([{ ...registration, handle: async () => null }]);
  assert.throws(() => asynchronous(event("message")), /invalid_extension_result/u);
  const failure = new Error("synthetic callback failure");
  const handler = extension([{ ...registration, handle: () => { throw failure; } }]);
  assert.throws(() => handler(event("message")), error => error === failure);
  assert.deepEqual(handler(event("notice")), { eventVersion: 1, invocation: null });
});
