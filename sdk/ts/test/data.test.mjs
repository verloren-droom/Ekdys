import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { DataValidationError, storage } from "../dist/ekdys-sdk.js";

const action = (value) => storage.parseAction(JSON.stringify(value));
const result = (value) => storage.parseResult(JSON.stringify(value));
const read = (id, revision = null, value = null) => ({
  version: 1, kind: "data_result", id, status: "read", operation: "read", revision, value,
});
const committed = (id, revision) => ({
  version: 1, kind: "data_result", id, status: "committed", operation: "write", revision, value: null,
});
const failure = (id, status, code) => ({ version: 1, kind: "data_result", id, status, code });

test("data requests snapshot the named selection without invoking accessors", () => {
  const selection = { id: 1, revision: 7, inputRevision: 3, action: "record", value: "one" };
  const wire = storage.request(selection);
  selection.value = "two";
  assert.equal(JSON.parse(wire).value, "one");
  assert.throws(() => storage.request({ ...selection, source: "subject:other" }), DataValidationError);
  assert.throws(() => storage.request({ ...selection, get value() { assert.fail("getter ran"); } }), DataValidationError);
});

test("transfers reject changing receipt fields before delivery", async () => {
  let reads = 0;
  const exchange = async () => ({
    id: 1,
    get receipt() { reads++; return "private data"; },
  });
  await assert.rejects(storage.download(exchange), { code: "invalid_data_result" });
  await assert.rejects(storage.upload(exchange, new Uint8Array(1)), { code: "invalid_upload_result" });
  assert.equal(reads, 0);
});

test("transform selects one record and bounds its private projection", () => {
  const selected = { dataVersion: 1, operation: "transform", record: "profile" };
  assert.deepEqual(action(selected), selected);
  const guarded = { ...selected, guards: ["policy", "membership", "upload", "previous"] };
  assert.deepEqual(action(guarded), guarded);
  for (const guards of [null, "policy", [], ["profile"], ["bad record"], ["policy", "policy"], ["a", "b", "c", "d", "e"]]) {
    assert.throws(() => action({ ...selected, guards }), DataValidationError);
  }
  assert.throws(() => action({ ...guarded, operation: "read" }), DataValidationError);
  assert.throws(() => action({ ...selected, expected: null }), DataValidationError);
  const projected = { ...read(1, null, "{}"), operation: "transform" };
  assert.deepEqual(result(projected), projected);
  assert.deepEqual(result({ ...projected, status: "committed", revision: "3" }).value, "{}");
  for (const malformed of [
    { ...projected, value: null },
    { ...projected, value: "你".repeat(683) },
    { ...projected, status: "committed" },
  ]) assert.throws(() => result(malformed), DataValidationError);
});

test("temporary actions and receipts keep the authenticated subject outside plugin selection", () => {
  const load = { dataVersion: 1, operation: "read_temporary", record: "draft:one" };
  const save = { ...load, operation: "write_temporary", expected: null, value: "草稿" };
  for (const request of [load, save, { ...save, expected: "1", value: "" }]) {
    assert.deepEqual(action(request), request);
    assert.throws(() => action({ ...request, source: "subject:other" }), DataValidationError);
    assert.throws(() => action({ ...request, fileTransferPolicy: false }), DataValidationError);
  }
  for (const request of [{ ...save, expected: "01" }, { ...load, expected: null },
    { ...save, value: "é".repeat(1025) }, { ...load, record: "../draft" }]) {
    assert.throws(() => action(request), DataValidationError);
  }
  for (const receipt of [
    { ...read(1), operation: load.operation },
    { ...committed(2, "1"), operation: save.operation },
    { ...read(3, "1", "草稿"), operation: load.operation },
  ]) assert.deepEqual(result(receipt), receipt);
  assert.throws(() => result({ ...read(4), operation: save.operation }), DataValidationError);
  assert.throws(() => result({ ...committed(5, "1"), operation: load.operation }), DataValidationError);
});

test("SDK preserves exact CAS revisions through missing, create, update and conflict receipts", () => {
  const firstRead = JSON.parse(storage.request({ id: 1, revision: 7, inputRevision: 3, action: "record", value: '{"operation":"read"}' }));
  assert.deepEqual(firstRead, {
    version: 1, kind: "data", id: 1, revision: 7, inputRevision: 3,
    action: "record", value: '{"operation":"read"}',
  });
  assert.deepEqual(result(read(1)), read(1));
  const create = action({ dataVersion: 1, operation: "write", record: "subject:alice", expected: null, value: "first" });
  assert.equal(create.expected, null);
  assert.deepEqual(result(committed(2, "1")), committed(2, "1"));
  assert.equal(result(read(3, "1", "first")).value, "first");
  const next = action({ ...create, expected: "1", value: "updated" });
  assert.equal(next.expected, "1");
  assert.equal(result(committed(4, "2")).revision, "2");
  assert.deepEqual(result(failure(5, "rejected", "storage_revision_conflict")),
    failure(5, "rejected", "storage_revision_conflict"));
  assert.deepEqual(result(read(6, "2", "updated")), read(6, "2", "updated"));

  // Database revisions extend beyond JS's safe numeric integers. Preserve the
  // exact wire string through read, CAS selection and committed receipt.
  const maximum = "9223372036854775807";
  assert.equal(result(read(7, maximum, "latest")).revision, maximum);
  assert.equal(action({ ...next, expected: maximum }).expected, maximum);
  assert.equal(result(committed(8, maximum)).revision, maximum);
  for (const revision of [0, 1, Number.MAX_SAFE_INTEGER, "", "0", "01", "+1", "1.0", "1e1", " 1", "1 ",
    "9223372036854775808", "10000000000000000000", null]) {
    assert.throws(() => result(committed(8, revision)), DataValidationError);
    if (revision !== null) assert.throws(() => action({ ...next, expected: revision }), DataValidationError);
  }
  assert.equal(result(read(9, "2", "updated")).revision, "2");
});

test("unknown writes remain distinct from rejection and cannot masquerade as a committed receipt", () => {
  for (const code of ["storage_commit_unknown", "storage_commit_unknown_rollback_failed"]) {
    const unknown = failure(2, "unknown", code);
    assert.deepEqual(result(unknown), unknown);
    assert.throws(() => result({ ...unknown, status: "rejected" }), DataValidationError);
    assert.throws(() => result({ ...unknown, status: "committed", operation: "write", revision: "1", value: null }),
      DataValidationError);
  }
  assert.deepEqual(result(failure(0, "rejected", "invalid_input")), failure(0, "rejected", "invalid_input"));
  assert.throws(() => result(failure(0, "unknown", "permission_denied")), DataValidationError);
  assert.throws(() => result({ version: 1, kind: "result", id: 2, status: "accepted", code: "memory_accepted", revision: 7 }),
    DataValidationError);
  assert.throws(() => storage.parseResult(""), DataValidationError);
  assert.throws(() => storage.parseResult(JSON.stringify(committed(2, "1")).slice(0, -1)), DataValidationError);
  assert.deepEqual(result(read(3, "1", "explicit reconciliation")), read(3, "1", "explicit reconciliation"));
});

test("requests retain snapshot tokens, bounded Unicode and unused positive IDs without granting authority", () => {
  const exact = "🙂".repeat(128);
  const request = JSON.parse(storage.request({ id: Number.MAX_SAFE_INTEGER, revision: Number.MAX_SAFE_INTEGER, inputRevision: 1, action: "a".repeat(32), value: exact }));
  assert.equal(Buffer.byteLength(request.value), 512);
  assert.equal(request.id, Number.MAX_SAFE_INTEGER);
  assert.equal(request.inputRevision, 1);
  assert.deepEqual(JSON.parse(storage.request({ id: 2, revision: 4, inputRevision: 3, action: "record", value: "" })), {
    version: 1, kind: "data", id: 2, revision: 4, inputRevision: 3, action: "record", value: "",
  });
  for (const id of [0, -1, 0.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, "1", null]) {
    assert.throws(() => storage.request({ id, revision: 4, inputRevision: 3, action: "record", value: "read" }), DataValidationError);
    assert.throws(() => storage.request({ id: 1, revision: id, inputRevision: 3, action: "record", value: "read" }), DataValidationError);
    assert.throws(() => storage.request({ id: 1, revision: 4, inputRevision: id, action: "record", value: "read" }), DataValidationError);
  }
  for (const value of [exact + "x", "\ud800", "\udc00", "secret\ntext", "x\u0085y", 1]) {
    assert.throws(() => storage.request({ id: 3, revision: 4, inputRevision: 3, action: "record", value }), DataValidationError);
  }
  for (const name of ["", "Record", "with.dot", "a".repeat(33)]) {
    assert.throws(() => storage.request({ id: 3, revision: 4, inputRevision: 3, action: name, value: "read" }), DataValidationError);
  }
  // Builders keep no request counter or replay queue. A new connection must
  // obtain its own host snapshot/floor rather than infer approval from this call.
  assert.equal(JSON.parse(storage.request({ id: 4, revision: 4, inputRevision: 3, action: "record", value: "fresh operation" })).id, 4);
});

test("record and body limits preserve exact empty, Unicode and escaped contents after boundary rejection", () => {
  const base = { dataVersion: 1, operation: "write", record: "subject:alice", expected: null, value: "" };
  for (const value of ["", "🙂".repeat(512), "\u0000".repeat(2048), '"\\\n\r\t']) {
    const write = action({ ...base, value });
    assert.equal(write.value, value);
    assert.equal(result(read(1, "1", value)).value, value);
  }
  assert.equal(action({ ...base, record: "a".repeat(64) }).record.length, 64);
  for (const record of ["", "a".repeat(65), "subject:Alice", "subject/alice", "记录", null]) {
    assert.throws(() => action({ ...base, record }), DataValidationError);
  }
  for (const value of ["🙂".repeat(512) + "x", "\u0000".repeat(2049), "\ud800", "\udc00", null, {}]) {
    assert.throws(() => action({ ...base, value }), DataValidationError);
    assert.throws(() => result(read(1, "1", value)), DataValidationError);
  }
  assert.deepEqual(result(read(2, "2", "recovered")), read(2, "2", "recovered"));
});

test("strict storage and data envelopes reject extra, missing, duplicate and mismatched receipt fields", () => {
  const readAction = { dataVersion: 1, operation: "read", record: "subject:alice" };
  assert.deepEqual(action(readAction), readAction);
  for (const candidate of [
    { ...readAction, expected: null }, { ...readAction, value: null }, { ...readAction, path: "records.db" },
    { ...readAction, namespace: "other" }, { ...readAction, dataVersion: 2 }, { ...readAction, operation: "delete" },
    { dataVersion: 1, operation: "write", record: "subject:alice", value: "missing expected" },
    { dataVersion: 1, operation: "write", record: "subject:alice", expected: null },
  ]) assert.throws(() => action(candidate), DataValidationError);
  for (const candidate of [
    { ...read(1), value: "unversioned" }, { ...read(1, "1", "record"), value: null },
    { ...read(1), operation: "write" }, { ...committed(1, "1"), value: "unexpected body" },
    { ...committed(1, "1"), operation: "read" }, { ...read(1), id: 0 },
    { ...read(1), code: "extra" }, { ...read(1), status: "accepted" },
    { ...failure(1, "rejected", "permission_denied"), record: "subject:alice" },
    failure(1, "rejected", "private diagnostic text"),
  ]) assert.throws(() => result(candidate), DataValidationError);
  for (const parser of [storage.parseAction, storage.parseResult]) {
    assert.throws(() => parser("null"), DataValidationError);
    assert.throws(() => parser("[]"), DataValidationError);
    assert.throws(() => parser(" ".repeat(24_577)), DataValidationError);
  }
  assert.throws(() => storage.parseAction(JSON.stringify(readAction).replace('"dataVersion":1',
    '"dataVersion":1,"dataVersion":1')), DataValidationError);
  assert.throws(() => storage.parseResult(JSON.stringify(read(1)).replace('"id":1', '"id":1,"id":1')),
    DataValidationError);
  assert.deepEqual(action(readAction), readAction);
});

test("real reference plugin selects the authenticated subject's record and rejects client-selected targets", async () => {
  const source = await readFile(new URL("../../../tests/fixtures/plugins/storage-js/plugin.js", import.meta.url), "utf8");
  const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
  new vm.Script(source).runInContext(context, { timeout: 100 });
  const invoke = (input) => {
    context.input = input;
    return JSON.parse(new vm.Script("JSON.stringify(handle(input))").runInContext(context, { timeout: 100 }));
  };
  const initial = invoke({ eventVersion: 1, state: null, event: null });
  assert.deepEqual(initial.view.input, { id: "record", label: "Record operation", maxBytes: 512 });
  const selected = (id, subject, operation) => invoke({
    dataVersion: 1, state: initial.state,
    request: { id, source: subject, action: "record", value: JSON.stringify(operation) },
  });
  for (const subject of ["subject:alice", "subject:bob", `subject:${"a".repeat(56)}`]) {
    assert.equal(action(selected(1, subject, { operation: "read" })).record, subject);
    const write = action(selected(2, subject, { operation: "write", expected: null, value: "draft" }));
    assert.equal(write.record, subject);
    assert.equal(write.value, "draft");
    assert.equal(action(selected(3, subject, { operation: "write", expected: "1", value: "updated" })).expected, "1");
  }
  for (const operation of [
    { operation: "read", record: "subject:bob" },
    { operation: "write", expected: null, value: "draft", record: "subject:bob" },
    { operation: "write", value: "draft" }, { operation: "delete" }, null,
  ]) assert.throws(() => selected(4, "subject:alice", operation));
  for (const subject of ["subject:Alice", "subject:alice/other", `subject:${"a".repeat(57)}`, "dev.ekdys.other"]) {
    assert.throws(() => selected(5, subject, { operation: "read" }));
  }
  assert.deepEqual(action(selected(6, "subject:alice", { operation: "read" })),
    { dataVersion: 1, operation: "read", record: "subject:alice" });
  assert.throws(() => invoke({ eventVersion: 1, state: null, event: { action: "record", value: "write" } }));
});
