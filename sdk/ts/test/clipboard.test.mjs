import test from "node:test";
import assert from "node:assert/strict";
import { createClipboardRead, createClipboardWrite, createClipboardClient, ClipboardError, parseClipboardRequest, parseClipboardResult, parseManifest } from "../dist/ekdys-sdk.js";

test("clipboard messages keep types, unicode, budgets and exact shapes", () => {
  const read = createClipboardRead(4);
  const write = createClipboardWrite("\n🙂");
  assert.deepEqual(parseClipboardRequest(JSON.stringify(write)), write);
  assert.deepEqual(parseClipboardResult('{"clipboardVersion":1,"operation":"read","text":"🙂"}', read).text, "🙂");
  assert.equal(parseClipboardResult('{"clipboardVersion":1,"operation":"read","text":null}', read).text, null);
  assert.deepEqual(parseClipboardResult('{"clipboardVersion":1,"operation":"write"}', write), { clipboardVersion: 1, operation: "write" });
  for (const n of [0, -1, 8193, 1.5, NaN, Infinity]) assert.throws(() => createClipboardRead(n));
  for (const text of ["x".repeat(8193), "\ud800"]) assert.throws(() => createClipboardWrite(text));
  for (const request of ['{"clipboardVersion":1,"operation":"read","maxBytes":1,"approved":true}', '{"clipboardVersion":1,"operation":"read","maxBytes":1,"maxBytes":1}', '{"clipboardVersion":1,"operation":"write","text":null}']) assert.throws(() => parseClipboardRequest(request));
  for (const result of ['{"clipboardVersion":1,"operation":"read"}', '{"clipboardVersion":1,"operation":"read","text":"🙂x"}', '{"clipboardVersion":1,"operation":"write"}', '{"clipboardVersion":1,"operation":"read","text":null,"grant":true}']) assert.throws(() => parseClipboardResult(result, read));
});

test("clipboard client declarations cannot become server permissions", () => {
  const manifest = { formatVersion:1, id:"dev.test.clipboard", version:"0.1.1", publisher:"dev.test", apiVersion:1, target:"client", entry:"plugin.js", permissions:[{ capability:"client.clipboard.read", scope:"self", purpose:"Paste when requested", required:false }] };
  assert.equal(parseManifest(JSON.stringify(manifest)).permissions[0].required, false);
  assert.throws(() => parseManifest(JSON.stringify({...manifest, target:"server"})));
  assert.throws(() => parseManifest(JSON.stringify({...manifest, permissions:[{...manifest.permissions[0], capability:"host.app.handle"}]})));
});

test("get/set send one request and preserve refusals and unknown writes without retry", async () => {
  let calls = 0;
  const clipboard = createClipboardClient(async request => {
    calls++;
    return { result: JSON.stringify(request.operation === "read"
      ? { clipboardVersion:1, operation:"read", text:"synthetic" }
      : { clipboardVersion:1, operation:"write" }) };
  });
  assert.equal(await clipboard.getClipboardData(), "synthetic");
  await clipboard.setClipboardData("synthetic");
  assert.equal(calls, 2);
  const denied = createClipboardClient(async () => { calls++; return {error:"permission_denied"}; });
  await assert.rejects(denied.getClipboardData(), error => error instanceof ClipboardError && error.code === "permission_denied");
  const failed = createClipboardClient(async () => { calls++; throw new Error("must not escape"); });
  await assert.rejects(failed.setClipboardData("synthetic"), error => error.code === "clipboard_write_unknown" && !error.message.includes("escape"));
  assert.equal(calls, 4);
  const abort = new AbortController(); abort.abort();
  await assert.rejects(clipboard.getClipboardData({signal:abort.signal}), error => error.code === "clipboard_cancelled");
  assert.equal(calls, 4);
});
