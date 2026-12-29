import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { EventValidationError, events, storage } from "../dist/ekdys-sdk.js";

const key = "1234567890abcdef1234567890abcdef";
const otherKey = "abcdef1234567890abcdef1234567890";
const output = (payload, topic = "notice") => ({ publishVersion: 1, topic, payload });
const receipt = (id, status, fields = {}, operationKey = key) => ({
  version: 1, kind: "event_result", id, key: operationKey, status, ...fields,
});
const result = (value) => events.parseResult(JSON.stringify(value));
const selected = (value) => events.parsePublished(JSON.stringify(value));

test("lost publication receipt reconciles by the original key without inventing a view commit", () => {
  const value = JSON.stringify({ topic: "notice", payload: { text: "Synthetic event", count: 1 } });
  const first = JSON.parse(events.request({ operation: "publish", id: 4, key, revision: 7, inputRevision: 3, action: "record", value }));
  assert.deepEqual(first, {
    version: 1, kind: "event", id: 4, operation: "publish", key,
    revision: 7, inputRevision: 3, action: "record", value,
  });
  // These are protocol-consumer observations, not a simulated database: a lost
  // response confirms nothing. A new connection queries its retained key with
  // a fresh request ID instead of deriving a commit from snapshot/requestFloor.
  const lookup = JSON.parse(events.request({ operation: "lookup", id: 11, key }));
  assert.deepEqual(lookup, { version: 1, kind: "event", id: 11, operation: "lookup", key });
  const found = receipt(11, "found", { topic: "notice", payload: { text: "Synthetic event", count: 1 } });
  assert.deepEqual(result(found), found);
  const reconciled = JSON.parse(events.request({ operation: "publish", id: 12, key, revision: 9, inputRevision: 8, action: first.action, value: first.value }));
  assert.equal(reconciled.key, first.key);
  assert.equal(reconciled.action, first.action);
  assert.equal(reconciled.value, first.value);
  assert.deepEqual(result(receipt(12, "committed", { duplicate: true })),
    receipt(12, "committed", { duplicate: true }));
  assert.deepEqual(result(receipt(13, "missing", {}, otherKey)), receipt(13, "missing", {}, otherKey));
  assert.deepEqual(result(receipt(14, "committed", { duplicate: false }, otherKey)),
    receipt(14, "committed", { duplicate: false }, otherKey));
  assert.equal(Object.hasOwn(result(found), "revision"), false,
    "an event-log receipt does not assert application state or a view revision");
});

test("unknown commits remain unknown until an explicit lookup returns a complete result", () => {
  for (const code of ["storage_commit_unknown", "storage_commit_unknown_rollback_failed"]) {
    const unknown = receipt(8, "unknown", { code });
    assert.deepEqual(result(unknown), unknown);
    assert.throws(() => result({ ...unknown, status: "rejected" }), EventValidationError);
    assert.throws(() => result({ ...unknown, status: "committed", duplicate: false }), EventValidationError);
    assert.throws(() => events.parseResult(JSON.stringify(unknown).slice(0, -1)), EventValidationError);
  }
  for (const code of ["permission_denied", "storage_quota_exceeded", "event_key_conflict"]) {
    assert.deepEqual(result(receipt(9, "rejected", { code })), receipt(9, "rejected", { code }));
    assert.throws(() => result(receipt(9, "unknown", { code })), EventValidationError);
  }
  assert.deepEqual(result(receipt(0, "rejected", { code: "invalid_input" })),
    receipt(0, "rejected", { code: "invalid_input" }));
  assert.deepEqual(result(receipt(10, "found", { topic: "notice", payload: "reconciled" })),
    receipt(10, "found", { topic: "notice", payload: "reconciled" }));
});

test("publication and lookup requests preserve strong keys and the original bounded input", () => {
  const exact = "🙂".repeat(128);
  const maximum = Number.MAX_SAFE_INTEGER;
  const first = JSON.parse(events.request({ operation: "publish", id: maximum, key, revision: maximum, inputRevision: 1, action: "a".repeat(32), value: exact }));
  assert.equal(Buffer.byteLength(first.value), 512);
  assert.equal(first.id, maximum);
  assert.deepEqual(JSON.parse(events.request({ operation: "lookup", id: maximum, key })), {
    version: 1, kind: "event", id: maximum, operation: "lookup", key,
  });
  for (const invalidKey of ["", "0".repeat(32), key.toUpperCase(), key.slice(1), key + "0", "g".repeat(32),
    ` ${key}`, `${key} `, 1, null]) {
    assert.throws(() => events.request({ operation: "publish", id: 1, key: invalidKey, revision: 3, inputRevision: 2, action: "record", value: "" }), EventValidationError);
    assert.throws(() => events.request({ operation: "lookup", id: 2, key: invalidKey }), EventValidationError);
  }
  for (const number of [0, -1, 0.5, NaN, Infinity, maximum + 1, "1", null]) {
    assert.throws(() => events.request({ operation: "publish", id: number, key, revision: 3, inputRevision: 2, action: "record", value: "" }), EventValidationError);
    assert.throws(() => events.request({ operation: "publish", id: 1, key, revision: number, inputRevision: 2, action: "record", value: "" }), EventValidationError);
    assert.throws(() => events.request({ operation: "publish", id: 1, key, revision: 3, inputRevision: number, action: "record", value: "" }), EventValidationError);
    assert.throws(() => events.request({ operation: "lookup", id: number, key }), EventValidationError);
  }
  for (const value of [exact + "a", "\ud800", "\udc00", "line\nend", "x\u0085y", null, 1]) {
    assert.throws(() => events.request({ operation: "publish", id: 1, key, revision: 3, inputRevision: 2, action: "record", value }), EventValidationError);
  }
  for (const action of ["", "Record", "with.dot", "a".repeat(33), null]) {
    assert.throws(() => events.request({ operation: "publish", id: 1, key, revision: 3, inputRevision: 2, action, value: "" }), EventValidationError);
  }
  assert.equal(JSON.parse(events.request({ operation: "publish", id: 2, key: otherKey, revision: 3, inputRevision: 2, action: "record", value: "" })).value, "");
});

test("publication payloads retain empty, escaped, Unicode and exact serialized byte boundaries", () => {
  for (const payload of [null, true, false, 0, 0.5, [], {}, "", { text: "🙂", newline: "\n" }]) {
    assert.deepEqual(selected(output(payload)), output(payload));
    assert.deepEqual(result(receipt(1, "found", { topic: "notice", payload })),
      receipt(1, "found", { topic: "notice", payload }));
  }
  for (const payload of ["x".repeat(2046), '"'.repeat(1023), "\u0000".repeat(341), "🙂".repeat(511) + "aa"]) {
    assert.equal(Buffer.byteLength(JSON.stringify(payload)), 2048);
    assert.equal(selected(output(payload)).payload, payload);
    assert.equal(result(receipt(2, "found", { topic: "notice", payload })).payload, payload);
    assert.throws(() => selected(output(payload + "x")), EventValidationError);
    assert.throws(() => result(receipt(2, "found", { topic: "notice", payload: payload + "x" })), EventValidationError);
  }
  for (const payload of ["\ud800", "\udc00", { "\ud800": "invalid key" }, Number.MAX_SAFE_INTEGER + 1]) {
    assert.throws(() => selected(output(payload)), EventValidationError);
    assert.throws(() => result(receipt(3, "found", { topic: "notice", payload })), EventValidationError);
  }
  let nested = null;
  for (let index = 0; index < 33; index++) nested = [nested];
  assert.throws(() => selected(output(nested)), EventValidationError);
  assert.throws(() => result(receipt(3, "found", { topic: "notice", payload: nested })), EventValidationError);
  assert.deepEqual(selected(output({ text: "after rejection" })), output({ text: "after rejection" }));
});

test("found receipts bound the original payload bytes across Rust and JavaScript number formatting", () => {
  const wire = (payload, field = '"payload"') =>
    `{"version":1,"kind":"event_result","id":1,"key":"${key}","status":"found","topic":"notice",${field}:${payload}}`;
  // The host parses a worker's 0.000001 values and its compact serde_json
  // encoder returns 1e-6. Both preserve the same finite noninteger values.
  const compactNumbers = `[${Array(300).fill("1e-6").join(",")}]`;
  assert.equal(Buffer.byteLength(compactNumbers), 1501);
  const numbers = JSON.parse(compactNumbers);
  assert.equal(Buffer.byteLength(JSON.stringify(numbers)), 2701);
  assert.deepEqual(events.parseResult(wire(compactNumbers)).payload, numbers);
  assert.deepEqual(events.parseResult(wire(compactNumbers, '"\\u0070ayload"')).payload, numbers);
  assert.throws(() => selected(output(numbers)), EventValidationError,
    "local JS output preflight keeps its own serialized budget; Rust validates final output independently");

  const exactString = JSON.stringify("x".repeat(2046));
  assert.equal(Buffer.byteLength(exactString), 2048);
  assert.equal(events.parseResult(wire(` \n${exactString}\t `)).payload, "x".repeat(2046),
    "whitespace around the root value is outside its value span");
  assert.throws(() => events.parseResult(wire(JSON.stringify("x".repeat(2047)))), EventValidationError);

  const escapedString = `"${"\\u0061".repeat(341)}"`;
  assert.equal(Buffer.byteLength(escapedString), 2048);
  assert.equal(events.parseResult(wire(escapedString)).payload, "a".repeat(341));
  assert.throws(() => events.parseResult(wire(`"${"\\u0061".repeat(342)}"`)), EventValidationError,
    "decoded strings do not hide an oversized original value span");
  assert.deepEqual(events.parseResult(wire(`[${" ".repeat(2045)}0]`)).payload, [0]);
  assert.throws(() => events.parseResult(wire(`[${" ".repeat(2046)}0]`)), EventValidationError,
    "insignificant whitespace inside the payload still consumes original wire bytes");

  const nested = { payload: [0.000001, { text: 'quoted "[,{}]" and \\ content' }] };
  assert.deepEqual(events.parseResult(wire(JSON.stringify(nested))).payload, nested);
  const nestedSameName = { payload: { payload: "nested" } };
  assert.deepEqual(events.parseResult(wire(JSON.stringify(nestedSameName))).payload, nestedSameName,
    "only the root payload field controls the wire budget");
  assert.throws(() => events.parseResult(wire(JSON.stringify({ payload: 0, text: "x".repeat(2048) }))),
    EventValidationError, "a nested same-named field cannot replace the root payload span");
  assert.throws(() => events.parseResult(wire('null,"\\u0070ayload":0')), EventValidationError,
    "literal and escaped duplicate root keys retain strict rejection");
  assert.throws(() => events.parseResult(wire('[1e-6')), EventValidationError,
    "the field locator never substitutes for JSON syntax validation");
});

test("event receipts reject data, memory acceptance and malformed or contradictory envelopes", () => {
  const committed = receipt(1, "committed", { duplicate: false });
  const found = receipt(2, "found", { topic: "notice", payload: null });
  const missing = receipt(3, "missing");
  for (const candidate of [
    { version: 1, kind: "result", id: 1, status: "accepted", code: "memory_accepted", revision: 2 },
    { version: 1, kind: "data_result", id: 1, status: "committed", operation: "write", revision: "1", value: null },
    { ...committed, version: 2 }, { ...committed, kind: "result" }, { ...committed, status: "accepted" },
    { ...committed, duplicate: "false" }, { ...committed, key: "0".repeat(32) }, { ...committed, id: 0 },
    { ...committed, id: Number.MAX_SAFE_INTEGER + 1 }, { ...committed, revision: 2 },
    { ...found, topic: "Notice" }, { ...found, state: null }, { ...found, payload: "x".repeat(2047) },
    { ...missing, payload: null }, { ...missing, duplicate: false },
    receipt(1, "rejected", { code: "private diagnostic text" }),
    receipt(1, "unknown", { code: "permission_denied" }), receipt(1, "unknown", { code: "storage_commit_unknown", topic: "notice" }),
    { ...missing, status: "unavailable" },
  ]) assert.throws(() => result(candidate), EventValidationError);
  for (const source of ["", "null", "[]", JSON.stringify(committed).slice(0, -1),
    JSON.stringify(committed).replace('"id":1', '"id":1,"id":1'),
    JSON.stringify(found).replace('"payload":null', '"payload":{"name":1,"name":2}'),
    JSON.stringify(missing) + "{}", " ".repeat(24_577)]) {
    assert.throws(() => events.parseResult(source), EventValidationError);
  }
  assert.deepEqual(result(found), found);
});

test("selected event output refuses hidden routing, missing fields and duplicate payload keys", () => {
  for (const candidate of [
    { ...output(null), source: "subject:bob" }, { ...output(null), state: null },
    { ...output(null), events: [] }, { ...output(null), publishVersion: 2 },
    { publishVersion: 1, topic: "notice" }, { ...output(null), topic: "Notice" },
    { ...output(null), topic: "a".repeat(33) },
  ]) assert.throws(() => selected(candidate), EventValidationError);
  assert.throws(() => events.parsePublished('{"publishVersion":1,"topic":"notice","payload":{"x":1,"x":2}}'),
    EventValidationError);
  const valid = JSON.stringify(output(null));
  assert.deepEqual(events.parsePublished(valid.padEnd(16_384, " ")), output(null));
  assert.throws(() => events.parsePublished(valid.padEnd(16_385, " ")), EventValidationError);
  assert.deepEqual(selected(output(null, "a".repeat(32))), output(null, "a".repeat(32)));
});

test("real reference plugin independently selects event contents while retaining record operations", async () => {
  const source = await readFile(new URL("../../../tests/fixtures/plugins/storage-js/plugin.js", import.meta.url), "utf8");
  const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
  new vm.Script(source).runInContext(context, { timeout: 100 });
  const invoke = (input) => {
    context.input = input;
    return JSON.parse(new vm.Script("JSON.stringify(handle(input))").runInContext(context, { timeout: 100 }));
  };
  const initial = invoke({ eventVersion: 1, state: null, event: null });
  const publish = (subject, value, action = "record") => invoke({
    publishVersion: 1, request: { source: subject, key, action, value: JSON.stringify(value) },
  });
  for (const subject of ["subject:alice", "subject:bob", `subject:${"a".repeat(56)}`]) {
    assert.deepEqual(selected(publish(subject, { topic: "notice", payload: { text: "Synthetic event" } })),
      output({ text: "Synthetic event" }));
    assert.deepEqual(selected(publish(subject, { topic: "notice", payload: null })), output(null));
  }
  for (const subject of ["subject:Alice", "subject:alice/other", `subject:${"a".repeat(57)}`, "dev.ekdys.other"]) {
    assert.throws(() => publish(subject, { topic: "notice", payload: null }));
  }
  for (const value of [null, [], { topic: "notice" }, { topic: "Notice", payload: null },
    { topic: "notice", payload: null, record: "subject:bob" },
    { topic: "notice", payload: null, source: "subject:bob" }]) {
    assert.throws(() => publish("subject:alice", value));
  }
  assert.throws(() => publish("subject:alice", { topic: "notice", payload: null }, "other"));
  assert.deepEqual(storage.parseAction(JSON.stringify(invoke({
    dataVersion: 1, state: initial.state,
    request: { id: 1, source: "subject:alice", action: "record", value: '{"operation":"read"}' },
  }))), { dataVersion: 1, operation: "read", record: "subject:alice" });
  assert.deepEqual(invoke({ eventVersion: 1, state: null, event: null }), initial,
    "event selection does not replace the reference application's in-memory state or view");
});
