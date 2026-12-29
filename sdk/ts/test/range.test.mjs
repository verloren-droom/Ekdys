import { getEventListeners } from "node:events";
import assert from "node:assert/strict";
import test from "node:test";
import { DataValidationError, MAX_RECORD_BYTES, MAX_RECORD_RANGE_BYTES, RecordDownloadError, storage } from "../dist/ekdys-sdk.js";

const maximumRevision = "9223372036854775807";
const range = (id, revision, totalBytes, offset, bytes) => ({
  version: 1, kind: "data_result", id, status: "range", operation: "read_range",
  revision, totalBytes, offset, value: bytes === null ? null : Buffer.from(bytes).toString("base64"),
});
const failure = (id, code) => ({ version: 1, kind: "data_result", id, status: "rejected", code });
const parseRange = value => storage.parseRangeResult(JSON.stringify(value));
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};
const nextTurn = () => new Promise(resolve => setImmediate(resolve));
const fixture = size => Uint8Array.from({ length: size }, (_, index) => (index * 19 + 41) % 256);

function erasures(context) {
  const erased = [];
  const original = Uint8Array.prototype.fill;
  context.mock.method(Uint8Array.prototype, "fill", function(value, ...bounds) {
    const result = Reflect.apply(original, this, [value, ...bounds]);
    if (value === 0) erased.push(this);
    return result;
  });
  return erased;
}

function expectErased(erased, length) {
  assert.ok(erased.some(value => value.length === length && value.every(byte => byte === 0)),
    `owned buffer of ${length} bytes must be erased`);
}

test("range declarations keep exact CAS revisions and reject ambiguous bounds or client-selected extra fields", () => {
  const base = { dataVersion: 1, operation: "read_range", record: "subject:alice", expected: null, offset: 0, length: 8192 };
  assert.deepEqual(storage.parseAction(JSON.stringify(base)), base);
  for (const [expected, offset, length] of [["1", 1, 1], [maximumRevision, 65536, 8192], ["7", 0, 8192]]) {
    const action = { ...base, expected, offset, length };
    assert.deepEqual(storage.parseAction(JSON.stringify(action)), action);
  }
  for (const candidate of [
    { ...base, offset: 1 }, { ...base, offset: -1 }, { ...base, offset: 65537 }, { ...base, offset: 0.5 },
    { ...base, length: 0 }, { ...base, length: 8193 }, { ...base, length: 1.5 },
    { ...base, expected: "0" }, { ...base, expected: "01" }, { ...base, expected: "9223372036854775808" },
    { ...base, expected: 1 }, { ...base, value: "unused" }, { ...base, source: "subject:bob" },
    { ...base, path: "records.db" }, { ...base, record: "subject/alice" },
  ]) assert.throws(() => storage.parseAction(JSON.stringify(candidate)), DataValidationError);
  for (const field of Object.keys(base)) {
    const candidate = { ...base };
    delete candidate[field];
    assert.throws(() => storage.parseAction(JSON.stringify(candidate)), DataValidationError);
  }
  assert.throws(() => storage.parseAction(JSON.stringify(base).replace('"offset":0', '"offset":0,"offset":0')),
    DataValidationError);
  assert.equal(MAX_RECORD_BYTES, 65536);
  assert.equal(MAX_RECORD_RANGE_BYTES, 8192);
});

test("strict range receipts preserve binary and empty values and reject noncanonical base64 before consumption", () => {
  for (const size of [0, 1, 2, 3, 8192]) {
    const bytes = fixture(size);
    const receipt = range(1, maximumRevision, size, 0, bytes);
    const decoded = parseRange(receipt);
    assert.deepEqual(decoded.result, receipt);
    assert.deepEqual(decoded.bytes, bytes);
    assert.deepEqual(storage.parseResult(JSON.stringify(receipt)), receipt);
    decoded.bytes.fill(0);
  }
  const absent = range(2, null, null, 0, null);
  assert.deepEqual(parseRange(absent), { result: absent, bytes: null });
  const present = range(3, "1", 4, 0, fixture(1));
  for (const value of ["AA", "AAA", "AB==", "AAB=", "AAAA=", "AA===", "AA==\n", " AA==", "_w==", "-w==",
    "AA==AA==", "A===", "====", "🙂", "AA==\u0000", Buffer.from(fixture(8193)).toString("base64")]) {
    assert.throws(() => parseRange({ ...present, value }), DataValidationError);
  }
  for (const candidate of [
    { ...present, totalBytes: 65537 }, { ...present, totalBytes: -1 }, { ...present, totalBytes: 4.5 },
    { ...present, offset: 5 }, { ...present, offset: -1 }, { ...present, totalBytes: 0 },
    { ...present, revision: "01" }, { ...present, revision: "9223372036854775808" },
    { ...present, operation: "read" }, { ...present, id: 0 }, { ...present, extra: 1 },
    { ...absent, offset: 1 }, { ...absent, totalBytes: 0 }, { ...absent, value: "" },
    { ...present, totalBytes: null }, { ...present, value: null },
  ]) assert.throws(() => parseRange(candidate), DataValidationError);
  assert.throws(() => storage.parseRangeResult(JSON.stringify(present).replace('"id":3', '"id":3,"id":3')),
    DataValidationError);
  assert.throws(() => storage.parseRangeResult(JSON.stringify(present).slice(0, -1)), DataValidationError);
  assert.throws(() => storage.parseRangeResult(JSON.stringify({
    version: 1, kind: "data_result", id: 1, status: "read", operation: "read", revision: "1", value: "text",
  })), DataValidationError);
  assert.deepEqual(parseRange(failure(4, "permission_denied")), {
    result: failure(4, "permission_denied"), bytes: null,
  });
});

test("a maximum binary record downloads in eight sequential exchanges with transport-owned IDs and exact revision pinning", async context => {
  const erased = erasures(context);
  const source = fixture(65536);
  const requests = [];
  const caller = new AbortController();
  let active = 0, peak = 0, allocated = Number.MAX_SAFE_INTEGER - 8;
  const value = await storage.download(async (request, signal) => {
    const id = ++allocated;
    active++;
    peak = Math.max(peak, active);
    assert.equal(signal.aborted, false);
    const wire = JSON.parse(storage.request({ id, revision: 7, inputRevision: 3, action: "record", value: JSON.stringify(request) }));
    assert.equal(wire.id, id);
    assert.deepEqual(JSON.parse(wire.value), request);
    requests.push({ ...request });
    await Promise.resolve();
    active--;
    return { id, receipt: JSON.stringify(range(id, maximumRevision, source.length, request.offset,
      source.subarray(request.offset, request.offset + request.length))) };
  }, { signal: caller.signal });
  assert.deepEqual(getEventListeners(caller.signal, "abort"), []);
  assert.equal(peak, 1);
  assert.equal(active, 0);
  assert.equal(allocated, Number.MAX_SAFE_INTEGER);
  assert.equal(requests.length, 8);
  for (const [index, request] of requests.entries()) {
    assert.deepEqual(request, { operation: "read_range", expected: index === 0 ? null : maximumRevision,
      offset: index * 8192, length: 8192 });
  }
  assert.equal(value.revision, maximumRevision);
  assert.deepEqual(value.value, source);
  assert.equal(erased.filter(bytes => bytes.length === 8192).length, 8);
  assert.ok(erased.every(bytes => bytes.every(byte => byte === 0)));
  assert.ok(!erased.includes(value.value), "success transfers the final buffer to its caller");
  value.value.fill(0);
});

test("short final ranges, empty existing records and missing records remain distinct complete outcomes", async () => {
  for (const size of [0, 1, 8193, 16401]) {
    const source = fixture(size);
    const requests = [];
    let id = 10;
    const downloaded = await storage.download(async request => {
      const expectedId = ++id;
      requests.push({ ...request });
      return { id: expectedId, receipt: JSON.stringify(range(expectedId, "7", size, request.offset,
        source.subarray(request.offset, request.offset + request.length))) };
    });
    assert.equal(requests.length, Math.max(1, Math.ceil(size / 8192)));
    assert.deepEqual(downloaded, { revision: "7", value: source });
    if (requests.length > 1) assert.equal(requests.at(-1).length, size - requests.at(-1).offset);
    downloaded.value.fill(0);
  }
  let calls = 0;
  assert.deepEqual(await storage.download(async request => {
    calls++;
    assert.equal(request.offset, 0);
    return { id: 99, receipt: JSON.stringify(range(99, null, null, 0, null)) };
  }), { revision: null, value: null });
  assert.equal(calls, 1);
});

test("a concurrent record change rejects its pinned continuation, erases partial data and requires an explicit fresh download", async context => {
  const erased = erasures(context);
  const original = fixture(8193);
  let calls = 0;
  await assert.rejects(storage.download(async request => {
    const id = ++calls;
    if (id === 1) return { id, receipt: JSON.stringify(range(id, "3", original.length, 0, original.subarray(0, 8192))) };
    assert.deepEqual(request, { operation: "read_range", expected: "3", offset: 8192, length: 1 });
    return { id, receipt: JSON.stringify(failure(id, "storage_revision_conflict")) };
  }), error => error instanceof RecordDownloadError && error.code === "record_download_rejected" &&
    error.rejectionCode === "storage_revision_conflict");
  assert.equal(calls, 2, "conflict cannot retry or restart the read automatically");
  expectErased(erased, 8192);
  expectErased(erased, 8193);
  const updated = await storage.download(async () => ({ id: 31,
    receipt: JSON.stringify(range(31, "4", 1, 0, Uint8Array.of(7))) }));
  assert.deepEqual(updated, { revision: "4", value: Uint8Array.of(7) });
});

test("mismatched IDs, revisions, totals, offsets and incomplete chunks cannot deliver or combine partial records", async context => {
  const erased = erasures(context);
  const source = fixture(16384);
  for (const corrupt of [
    receipt => ({ ...receipt, id: 1 }),
    receipt => ({ ...receipt, revision: "8" }),
    receipt => ({ ...receipt, totalBytes: 16385 }),
    receipt => ({ ...receipt, offset: 8191 }),
    receipt => ({ ...receipt, value: Buffer.from(source.subarray(8192, -1)).toString("base64") }),
    () => range(2, null, null, 0, null),
    () => ({ version: 1, kind: "data_result", id: 2, status: "read", operation: "read", revision: "7", value: "text" }),
    () => ({ version: 1, kind: "data_result", id: 2, status: "unknown", code: "storage_commit_unknown" }),
  ]) {
    let calls = 0;
    await assert.rejects(storage.download(async request => {
      const id = ++calls;
      const receipt = range(id, "7", source.length, request.offset,
        source.subarray(request.offset, request.offset + request.length));
      return { id, receipt: JSON.stringify(id === 1 ? receipt : corrupt(receipt)) };
    }), DataValidationError);
    assert.equal(calls, 2);
  }
  expectErased(erased, 16384);
  assert.ok(erased.every(bytes => bytes.every(byte => byte === 0)));
});

test("repeated or decreasing transport IDs abort partial downloads without retry and a fresh call can recover", async context => {
  const erased = erasures(context);
  const source = fixture(16385);
  for (const { ids, failAt } of [
    { ids: [41, 41, 57], failAt: 2 },
    { ids: [41, 40, 57], failAt: 2 },
    { ids: [Number.MAX_SAFE_INTEGER, 1, 2], failAt: 2 },
    { ids: [41, 57, 57], failAt: 3 },
    { ids: [41, 57, 42], failAt: 3 },
  ]) {
    const erasureStart = erased.length;
    let calls = 0, exchangeSignal;
    await assert.rejects(storage.download(async (request, signal) => {
      exchangeSignal = signal;
      const id = ids[calls++];
      assert.equal(signal.aborted, false);
      assert.deepEqual(request, { operation: "read_range", expected: calls === 1 ? null : "7",
        offset: (calls - 1) * 8192, length: calls === 3 ? 1 : 8192 });
      return { id, receipt: JSON.stringify(range(id, "7", source.length, request.offset,
        source.subarray(request.offset, request.offset + request.length))) };
    }), error => error instanceof DataValidationError && error.code === "invalid_data_result");
    assert.equal(calls, failAt, "a broken allocator cannot continue, retry or restart the download");
    assert.equal(exchangeSignal.aborted, true);
    const failedBuffers = erased.slice(erasureStart);
    assert.equal(failedBuffers.filter(bytes => bytes.length === 8192).length, failAt - 1);
    expectErased(failedBuffers, source.length);
    assert.ok(failedBuffers.every(bytes => bytes.every(byte => byte === 0)));
  }
  let id = 100, recoveredSignal;
  const recovered = await storage.download(async (request, signal) => {
    recoveredSignal = signal;
    id += 3; // Other request kinds may share this connection's allocator.
    return { id, receipt: JSON.stringify(range(id, "7", source.length, request.offset,
      source.subarray(request.offset, request.offset + request.length))) };
  });
  assert.equal(recoveredSignal.aborted, false);
  assert.equal(id, 109);
  assert.deepEqual(recovered, { revision: "7", value: source });
  assert.ok(!erased.includes(recovered.value), "successful ownership still passes to the caller");
  recovered.value.fill(0);
});

test("a dropped bound connection exposes a static transport failure, erases partial bytes and performs no retry", async context => {
  const erased = erasures(context);
  const cause = new Error("private socket description", { cause: new Error("private body") });
  let calls = 0, exchangeSignal;
  await assert.rejects(storage.download(async (request, signal) => {
    exchangeSignal = signal;
    const id = ++calls;
    if (id === 2) throw cause;
    return { id, receipt: JSON.stringify(range(id, "1", 8193, request.offset, fixture(8192))) };
  }), error => {
    assert.ok(error instanceof RecordDownloadError);
    assert.equal(error.code, "record_download_failed");
    assert.equal(error.message, error.code);
    assert.equal(error.rejectionCode, undefined);
    assert.equal(error.cause, cause);
    assert.equal(Object.prototype.propertyIsEnumerable.call(error, "cause"), false);
    assert.doesNotMatch(JSON.stringify(error) + error.stack, /private (socket|body)/);
    return true;
  });
  assert.equal(calls, 2);
  assert.equal(exchangeSignal.aborted, true);
  expectErased(erased, 8193);
});

test("caller cancellation stops a noncooperative in-flight range and ignores both late replies and late rejections", async context => {
  const erased = erasures(context);
  for (const late of ["reply", "rejection"]) {
    const caller = new AbortController();
    const entered = deferred(), pending = deferred();
    let calls = 0, exchangeSignal, inspected = 0;
    const result = storage.download(async (request, signal) => {
      exchangeSignal = signal;
      const id = ++calls;
      if (id === 1) return { id, receipt: JSON.stringify(range(id, "2", 8193, request.offset, fixture(8192))) };
      entered.resolve();
      return pending.promise;
    }, { signal: caller.signal });
    await entered.promise;
    caller.abort();
    await assert.rejects(result, error => error instanceof RecordDownloadError && error.code === "record_download_aborted");
    assert.equal(exchangeSignal.aborted, true);
    assert.equal(calls, 2);
    if (late === "reply") pending.resolve({ id: 2, get receipt() { inspected++; throw new Error("late receipt accessed"); } });
    else pending.reject(new Error("late transport failure"));
    await nextTurn();
    assert.equal(inspected, 0, "late receipts must never be parsed or decoded");
  }
  expectErased(erased, 8193);
});

test("the total deadline rejects even when the bound transport ignores cancellation and never returns a receipt", { timeout: 2000 }, async context => {
  const erased = erasures(context);
  const entered = deferred(), pending = deferred();
  let calls = 0, exchangeSignal;
  const result = storage.download(async (request, signal) => {
    exchangeSignal = signal;
    const id = ++calls;
    if (id === 1) return { id, receipt: JSON.stringify(range(id, "2", 8193, request.offset, fixture(8192))) };
    entered.resolve();
    return pending.promise;
  }, { timeoutMs: 50 });
  await entered.promise;
  await assert.rejects(result, error => error instanceof RecordDownloadError && error.code === "record_download_timeout");
  assert.equal(exchangeSignal.aborted, true);
  assert.equal(calls, 2);
  expectErased(erased, 8193);
  pending.reject(new Error("late timeout transport failure"));
  await nextTurn();
});

test("pre-cancelled and invalid consumers do not send and invalid first receipts cannot allocate or deliver a record", async () => {
  let calls = 0;
  const exchange = async () => { calls++; throw new Error("must not send"); };
  const caller = new AbortController();
  caller.abort();
  await assert.rejects(storage.download(exchange, { signal: caller.signal }),
    error => error instanceof RecordDownloadError && error.code === "record_download_aborted");
  for (const timeoutMs of [0, -1, 30001, 0.5, NaN, Infinity, "10", null]) {
    await assert.rejects(storage.download(exchange, { timeoutMs }),
      error => error instanceof RecordDownloadError && error.code === "invalid_record_download");
  }
  await assert.rejects(storage.download(exchange, null), RecordDownloadError);
  await assert.rejects(storage.download(exchange, { signal: null }), RecordDownloadError);
  await assert.rejects(storage.download(null), RecordDownloadError);
  assert.equal(calls, 0);
  for (const reply of [null, { id: 0, receipt: "{}" }, { id: 1, receipt: 1 },
    { id: 1, receipt: JSON.stringify(range(2, "1", 0, 0, new Uint8Array())) },
    { id: 1, receipt: JSON.stringify(range(1, "1", 2, 0, Uint8Array.of(1))) }]) {
    await assert.rejects(storage.download(async () => reply), DataValidationError);
  }
  const recovered = await storage.download(async () => ({ id: 33,
    receipt: JSON.stringify(range(33, "1", 0, 0, new Uint8Array())) }), { timeoutMs: 30000 });
  assert.deepEqual(recovered, { revision: "1", value: new Uint8Array() });
});
