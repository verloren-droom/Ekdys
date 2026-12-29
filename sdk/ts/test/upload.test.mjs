import { getEventListeners } from "node:events";
import assert from "node:assert/strict";
import test from "node:test";
import {
  DataValidationError, storage, MAX_RECORD_UPLOAD_CHUNK_BYTES, RecordUploadError,
  RecordUploadValidationError,
} from "../dist/ekdys-sdk.js";

const maximumRevision = "9223372036854775807";
const fixture = length => Uint8Array.from({ length }, (_, index) => (index * 29 + 173) % 256);
const base = (id, uploadId, status, code) => ({ version: 1, kind: "upload_result", id, uploadId, status, code });
const staged = (id, uploadId, nextOffset, totalBytes) => ({
  ...base(id, uploadId, "staged", "upload_staged"), nextOffset, totalBytes,
});
const committed = (id, uploadId, recordRevision = maximumRevision) => ({
  ...base(id, uploadId, "committed", "storage_committed"), recordRevision,
});
const reply = result => ({ id: result.id, receipt: JSON.stringify(result) });
const parseResult = result => storage.parseUploadResult(JSON.stringify(result));
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};
const nextTurn = () => new Promise(resolve => setImmediate(resolve));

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

test("upload selectors keep exact record CAS and bounded binary size without exposing storage paths or body", () => {
  const selector = { dataVersion: 1, operation: "write_upload", record: "subject:alice", expected: null, totalBytes: 0 };
  for (const totalBytes of [0, 1, 4096, 65536]) {
    for (const expected of [null, "1", maximumRevision]) {
      const selected = { ...selector, expected, totalBytes };
      assert.deepEqual(storage.parseAction(JSON.stringify(selected)), selected);
    }
  }
  for (const change of [
    { totalBytes: -1 }, { totalBytes: 65537 }, { totalBytes: 0.5 }, { totalBytes: "1" },
    { expected: 1 }, { expected: "01" }, { expected: "9223372036854775808" },
    { value: "body must not enter the selector" }, { path: "records.db" }, { source: "subject:bob" },
  ]) assert.throws(() => storage.parseAction(JSON.stringify({ ...selector, ...change })), DataValidationError);
  for (const field of Object.keys(selector)) {
    const incomplete = { ...selector };
    delete incomplete[field];
    assert.throws(() => storage.parseAction(JSON.stringify(incomplete)), DataValidationError);
  }
});

test("independent begin append and cancel constructors enforce bounded canonical data before transport", () => {
  assert.equal(MAX_RECORD_UPLOAD_CHUNK_BYTES, 4096);
  assert.deepEqual(JSON.parse(storage.uploadRequest({ operation: "begin", id: 12, revision: 7, inputRevision: 3, action: "record", value: '{"totalBytes":1}' })), {
    version: 1, kind: "upload", operation: "begin", id: 12, revision: 7, inputRevision: 3,
    action: "record", value: '{"totalBytes":1}',
  });
  for (const length of [0, 1, 2, 3, 4096]) {
    const value = Buffer.from(fixture(length)).toString("base64");
    assert.deepEqual(JSON.parse(storage.uploadRequest({ operation: "append", id: 13, uploadId: 12, offset: 0, value })), {
      version: 1, kind: "upload", operation: "append", id: 13, uploadId: 12, offset: 0, value,
    });
  }
  assert.deepEqual(JSON.parse(storage.uploadRequest({ operation: "cancel", id: Number.MAX_SAFE_INTEGER, uploadId: 12 })), {
    version: 1, kind: "upload", operation: "cancel", id: Number.MAX_SAFE_INTEGER, uploadId: 12,
  });
  for (const value of ["AA", "AB==", "AAB=", "AA==\n", " AA==", "_w==", "AA==AA==", "🙂",
    Buffer.from(fixture(4097)).toString("base64")]) {
    assert.throws(() => storage.uploadRequest({ operation: "append", id: 2, uploadId: 1, offset: 0, value }), RecordUploadValidationError);
  }
  for (const [id, uploadId, offset, value] of [[0, 1, 0, ""], [2, 0, 0, ""], [2, 1, -1, ""], [2, 1, 0.5, ""],
    [2, 1, 65537, ""], [2, 1, 65536, "AA=="]]) {
    assert.throws(() => storage.uploadRequest({ operation: "append", id, uploadId, offset, value }), RecordUploadValidationError);
  }
  for (const [id, revision, inputRevision, action, value] of [[0, 1, 1, "record", ""], [1, 0, 1, "record", ""], [1, 1, 0, "record", ""],
    [1, 1, 1, "Invalid", ""], [1, 1, 1, "record", "a".repeat(513)], [1, 1, 1, "record", "\ud800"]]) {
    assert.throws(() => storage.uploadRequest({ operation: "begin", id, revision, inputRevision, action, value }), RecordUploadValidationError);
  }
  assert.throws(() => storage.uploadRequest({ operation: "cancel", id: 1, uploadId: 0 }), RecordUploadValidationError);
});

test("strict receipts distinguish staged committed cancelled rejected and unknown with no permissive extra fields", () => {
  for (const result of [staged(1, 1, 0, 0), staged(2, 1, 4096, 65536), committed(3, 1),
    base(4, 1, "cancelled", "upload_cancelled"), base(0, 0, "rejected", "invalid_upload"),
    base(5, 1, "unknown", "storage_commit_unknown"), base(5, 1, "unknown", "storage_commit_unknown_rollback_failed")]) {
    assert.deepEqual(parseResult(result), result);
  }
  for (const result of [
    { ...staged(1, 1, 0, 1), extra: true }, { ...staged(1, 1, 0, 1), kind: "uploadResult" },
    staged(0, 1, 0, 1), staged(1, 0, 0, 1), staged(1, 1, -1, 1), staged(1, 1, 2, 1),
    staged(1, 1, 0, 65537), staged(1, 1, 0, 0.5), { ...staged(1, 1, 0, 1), code: "storage_committed" },
    committed(2, 1, "0"), committed(2, 1, "01"), committed(2, 1, "9223372036854775808"), committed(2, 1, 1),
    { ...committed(2, 1), totalBytes: 1 }, { ...committed(2, 1), recordRevision: undefined },
    base(2, 1, "unknown", "storage_revision_conflict"), base(2, 1, "rejected", "storage_commit_unknown"),
    base(2, 1, "rejected", "upload_staged"), base(2, 1, "cancelled", "permission_denied"),
    base(2, 1, "rejected", "unsafe detail"), base(2, 1, "done", "storage_committed"),
    { ...committed(2, 1), id: Number.MAX_SAFE_INTEGER + 1 },
  ]) assert.throws(() => parseResult(result), RecordUploadValidationError);
  const source = JSON.stringify(staged(1, 1, 0, 1));
  assert.throws(() => storage.parseUploadResult(source.replace('"id":1', '"id":1,"id":1')), RecordUploadValidationError);
  assert.throws(() => storage.parseUploadResult(source.slice(0, -1)), RecordUploadValidationError);
  assert.throws(() => storage.parseUploadResult(" ".repeat(1025)), RecordUploadValidationError);
});

test("a full binary record uses one begin and sixteen sequential chunks with transport-owned shared IDs", async context => {
  const erased = erasures(context);
  const source = fixture(65536);
  const untouched = new Uint8Array(source);
  const received = Buffer.alloc(source.length);
  let active = 0, peak = 0, calls = 0, uploadId;
  const caller = new AbortController();
  let allocated = Number.MAX_SAFE_INTEGER - 34;
  const result = await storage.upload(async (request, signal) => {
    const id = allocated += 2; // Another consumer may reserve intervening connection IDs.
    calls++;
    active++;
    peak = Math.max(peak, active);
    assert.equal(signal.aborted, false);
    await Promise.resolve();
    active--;
    if (request.operation === "begin") {
      uploadId = id;
      assert.deepEqual(request, { operation: "begin", totalBytes: source.length });
      const wire = JSON.parse(storage.uploadRequest({ operation: "begin", id, revision: 7, inputRevision: 3, action: "record", value: JSON.stringify({ totalBytes: request.totalBytes }) }));
      assert.equal(wire.id, id);
      return reply(staged(id, id, 0, source.length));
    }
    assert.equal(request.uploadId, uploadId);
    assert.equal(request.offset, (calls - 2) * 4096);
    const wire = JSON.parse(storage.uploadRequest({ operation: "append", id, uploadId: request.uploadId, offset: request.offset, value: request.value }));
    const chunk = Buffer.from(wire.value, "base64");
    assert.equal(chunk.length, 4096);
    chunk.copy(received, request.offset);
    const nextOffset = request.offset + chunk.length;
    return reply(nextOffset === source.length ? committed(id, uploadId) : staged(id, uploadId, nextOffset, source.length));
  }, source, { signal: caller.signal });
  assert.deepEqual(getEventListeners(caller.signal, "abort"), []);
  assert.deepEqual(result, { uploadId, recordRevision: maximumRevision });
  assert.equal(calls, 17);
  assert.equal(allocated, Number.MAX_SAFE_INTEGER);
  assert.equal(peak, 1);
  assert.deepEqual(received, Buffer.from(source));
  assert.deepEqual(source, untouched);
  assert.equal(erased.length, 1, "one owned snapshot, without an extra decoded or aggregate binary buffer");
  assert.equal(erased[0].length, source.length);
  assert.ok(erased[0].every(value => value === 0));
  assert.notEqual(erased[0], source);
});

test("empty records require the final empty append and all tail sizes preserve arbitrary binary without modifying input", async () => {
  for (const size of [0, 1, 2, 3, 4095, 4096, 4097, 65535]) {
    const source = fixture(size);
    const actual = [];
    let calls = 0;
    const result = await storage.upload(async request => {
      const id = ++calls;
      if (request.operation === "begin") return reply(staged(id, id, 0, size));
      const chunk = Buffer.from(request.value, "base64");
      assert.equal(chunk.length, Math.min(4096, size - request.offset));
      actual.push(...chunk);
      return reply(actual.length === size ? committed(id, 1, "1") : staged(id, 1, actual.length, size));
    }, source);
    assert.equal(calls, 1 + Math.max(1, Math.ceil(size / 4096)));
    assert.deepEqual(Uint8Array.from(actual), source);
    assert.deepEqual(result, { uploadId: 1, recordRevision: "1" });
  }
});

test("upload owns an immutable bounded snapshot while caller memory remains mutable and is never erased", async context => {
  const erased = erasures(context);
  const source = fixture(4097);
  const original = new Uint8Array(source);
  let calls = 0;
  const sent = [];
  await storage.upload(async request => {
    const id = ++calls;
    if (request.operation === "begin") {
      source.fill(99);
      return reply(staged(id, id, 0, original.length));
    }
    const chunk = Buffer.from(request.value, "base64");
    sent.push(...chunk);
    return reply(sent.length === original.length ? committed(id, 1) : staged(id, 1, sent.length, original.length));
  }, source);
  assert.deepEqual(Uint8Array.from(sent), original);
  assert.ok(source.every(value => value === 99));
  assert.equal(erased.length, 1);
  assert.notEqual(erased[0], source);
});

test("CAS conflict or permission revocation halts the sequence and preserves a clear rejected outcome", async context => {
  const erased = erasures(context);
  for (const failAt of [1, 2, 3]) {
    let calls = 0;
    const source = fixture(4097);
    let boundSignal;
    await assert.rejects(storage.upload(async (request, signal) => {
      boundSignal = signal;
      const id = ++calls;
      if (id === failAt) return reply(base(id, 1, "rejected", failAt === 3 ? "storage_revision_conflict" : "permission_denied"));
      return reply(staged(id, 1, request.operation === "begin" ? 0 : 4096, source.length));
    }, source), error => error instanceof RecordUploadError && error.code === "record_upload_rejected" &&
      error.detailCode === (failAt === 3 ? "storage_revision_conflict" : "permission_denied") && error.uploadId === 1);
    assert.equal(calls, failAt);
    assert.equal(boundSignal.aborted, true);
    assert.deepEqual(source, fixture(4097));
  }
  assert.equal(erased.length, 3);
  assert.ok(erased.every(value => value.every(byte => byte === 0)));
});

test("wrong begin metadata and replayed or forged staged acknowledgements never continue or declare success", async () => {
  for (const corrupt of [
    result => ({ ...result, id: 99 }), result => ({ ...result, uploadId: 99 }),
    result => ({ ...result, nextOffset: 0 }), result => ({ ...result, nextOffset: 4095 }),
    result => ({ ...result, nextOffset: 4097 }), result => ({ ...result, totalBytes: 8193 }),
    result => ({ ...result, extra: "untrusted" }), () => committed(2, 1),
    () => base(2, 1, "cancelled", "upload_cancelled"),
  ]) {
    let calls = 0;
    await assert.rejects(storage.upload(async () => {
      const id = ++calls;
      return { id, receipt: JSON.stringify(id === 1 ? staged(1, 1, 0, 8192) : corrupt(staged(2, 1, 4096, 8192))) };
    }, fixture(8192)), RecordUploadValidationError);
    assert.equal(calls, 2);
  }
  for (const bad of [staged(1, 1, 1, 1), staged(1, 1, 0, 2), committed(1, 1)]) {
    let calls = 0;
    await assert.rejects(storage.upload(async () => { calls++; return reply(bad); }, fixture(1)), RecordUploadValidationError);
    assert.equal(calls, 1);
  }
  let calls = 0;
  await assert.rejects(storage.upload(async () => {
    calls++;
    return reply(staged(7, 7, calls === 1 ? 0 : 4096, 8192));
  }, fixture(8192)), RecordUploadValidationError);
  assert.equal(calls, 2, "repeated expected IDs from a broken adapter are rejected too");
});

test("losing a final receipt or an explicit unknown commit requires read/CAS reconciliation and never retry or cancel", async () => {
  for (const finalReply of [
    () => reply(staged(2, 1, 1, 1)),
    () => ({ id: 2, receipt: JSON.stringify({ ...committed(2, 1), id: 77 }) }),
    () => reply({ ...committed(2, 1), extra: true }),
    () => reply(base(2, 1, "unknown", "storage_commit_unknown")),
    () => reply(base(2, 1, "unknown", "storage_commit_unknown_rollback_failed")),
  ]) {
    const operations = [];
    await assert.rejects(storage.upload(async request => {
      operations.push(request.operation);
      return request.operation === "begin" ? reply(staged(1, 1, 0, 1)) : finalReply();
    }, Uint8Array.of(7)), error => error instanceof RecordUploadError && error.code === "record_upload_unknown" &&
      error.uploadId === 1 && typeof error.detailCode === "string" && !error.message.includes("private"));
    assert.deepEqual(operations, ["begin", "append"]);
  }
});

test("transport loss keeps the local cause private and only marks dispatched final appends unknown", async context => {
  const erased = erasures(context);
  for (const size of [8192, 1]) {
    const final = size === 1;
    const cause = new Error("private socket description", { cause: new Error("private key") });
    const operations = [];
    await assert.rejects(storage.upload(request => {
      operations.push(request.operation);
      if (request.operation === "begin") return Promise.resolve(reply(staged(1, 1, 0, size)));
      if (final) return Promise.reject(cause);
      throw cause;
    }, fixture(size)), error => {
      assert.ok(error instanceof RecordUploadError);
      assert.equal(error.code, final ? "record_upload_unknown" : "record_upload_failed");
      assert.equal(error.message, error.code);
      assert.equal(error.uploadId, 1);
      assert.equal(error.detailCode, final ? "record_upload_failed" : undefined);
      assert.equal(error.cause, cause);
      assert.equal(Object.prototype.propertyIsEnumerable.call(error, "cause"), false);
      assert.doesNotMatch(JSON.stringify(error) + error.stack, /private (socket|key)/);
      return true;
    });
    assert.deepEqual(operations, ["begin", "append"]);
  }
  assert.equal(erased.length, 2);
  assert.ok(erased.every(bytes => bytes.every(value => value === 0)));
});

test("abort stops noncooperative I/O and ignores late receipts while distinguishing staging from an unknown final commit", async context => {
  const erased = erasures(context);
  for (const size of [1, 8192]) {
    for (const late of ["reply", "rejection"]) {
      const caller = new AbortController(), entered = deferred(), pending = deferred();
      let calls = 0, inspected = 0, boundSignal;
      const operation = storage.upload(async (request, signal) => {
        const id = ++calls;
        boundSignal = signal;
        if (request.operation === "begin") return reply(staged(id, id, 0, size));
        entered.resolve();
        return pending.promise;
      }, fixture(size), { signal: caller.signal });
      await entered.promise;
      caller.abort();
      await assert.rejects(operation, error => error instanceof RecordUploadError && error.uploadId === 1 &&
        error.code === (size === 1 ? "record_upload_unknown" : "record_upload_aborted") &&
        (size !== 1 || error.detailCode === "record_upload_aborted"));
      assert.equal(boundSignal.aborted, true);
      assert.deepEqual(getEventListeners(caller.signal, "abort"), []);
      assert.equal(calls, 2);
      if (late === "reply") pending.resolve({ id: 2, get receipt() { inspected++; throw new Error("must ignore late bytes"); } });
      else pending.reject(new Error("late I/O rejection"));
      await nextTurn();
      assert.equal(inspected, 0);
    }
  }
  assert.equal(erased.length, 4);
  assert.ok(erased.every(value => value.every(byte => byte === 0)));
});

test("one total deadline covers noncooperative begin and final append without accepting late success", { timeout: 2000 }, async () => {
  for (const stallBegin of [true, false]) {
    const pending = deferred();
    let calls = 0, inspected = 0, boundSignal;
    const operation = storage.upload(async (request, signal) => {
      calls++;
      boundSignal = signal;
      if (!stallBegin && request.operation === "begin") return reply(staged(1, 1, 0, 1));
      return pending.promise;
    }, Uint8Array.of(7), { timeoutMs: 40 });
    await assert.rejects(operation, error => error instanceof RecordUploadError &&
      error.code === (stallBegin ? "record_upload_timeout" : "record_upload_unknown") &&
      (stallBegin || error.detailCode === "record_upload_timeout"));
    assert.equal(calls, stallBegin ? 1 : 2);
    assert.equal(boundSignal.aborted, true);
    pending.resolve({ id: calls, get receipt() { inspected++; return JSON.stringify(committed(2, 1)); } });
    await nextTurn();
    assert.equal(inspected, 0);
  }
});

test("invalid or pre-aborted uploads perform no exchange or buffer allocation and bad first replies cannot start chunks", async context => {
  const erased = erasures(context);
  let calls = 0;
  const exchange = async () => { calls++; throw new Error("must not send"); };
  const caller = new AbortController();
  caller.abort();
  await assert.rejects(storage.upload(exchange, fixture(1), { signal: caller.signal }),
    error => error instanceof RecordUploadError && error.code === "record_upload_aborted");
  for (const bytes of [null, [], new ArrayBuffer(1), fixture(65537)]) {
    await assert.rejects(storage.upload(exchange, bytes), error => error instanceof RecordUploadError && error.code === "invalid_record_upload");
  }
  for (const timeoutMs of [0, -1, 1001, 0.5, NaN, Infinity, "10", null]) {
    await assert.rejects(storage.upload(exchange, fixture(1), { timeoutMs }),
      error => error instanceof RecordUploadError && error.code === "invalid_record_upload");
  }
  await assert.rejects(storage.upload(exchange, fixture(1), null), RecordUploadError);
  await assert.rejects(storage.upload(exchange, fixture(1), { signal: null }), RecordUploadError);
  await assert.rejects(storage.upload(null, fixture(1)), RecordUploadError);
  assert.equal(calls, 0);
  assert.equal(erased.length, 0);
  for (const response of [null, { id: 0, receipt: "{}" }, { id: 1, receipt: 1 }, reply(staged(1, 7, 0, 1))]) {
    await assert.rejects(storage.upload(async () => response, fixture(1)), RecordUploadValidationError);
  }
});
