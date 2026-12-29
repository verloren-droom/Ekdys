import test from "node:test";
import assert from "node:assert/strict";
import { clipboard, ClipboardError, ClipboardValidationError, plugins } from "../dist/ekdys-sdk.js";

test("clipboard messages keep types, unicode, budgets and exact shapes", () => {
  const read = clipboard.request({ operation: "read", maxBytes: 4 });
  const write = clipboard.request({ operation: "write", text: "\n🙂" });
  assert.deepEqual(clipboard.parseRequest(JSON.stringify(write)), write);
  assert.deepEqual(clipboard.parseResult('{"clipboardVersion":1,"operation":"read","text":"🙂"}', read).text, "🙂");
  assert.equal(clipboard.parseResult('{"clipboardVersion":1,"operation":"read","text":null}', read).text, null);
  assert.deepEqual(clipboard.parseResult('{"clipboardVersion":1,"operation":"write"}', write), { clipboardVersion: 1, operation: "write" });
  for (const n of [0, -1, 8193, 1.5, NaN, Infinity]) assert.throws(() => clipboard.request({ operation: "read", maxBytes: n }));
  for (const text of ["x".repeat(8193), "\ud800"]) assert.throws(() => clipboard.request({ operation: "write", text }));
  for (const request of ['{"clipboardVersion":1,"operation":"read","maxBytes":1,"approved":true}', '{"clipboardVersion":1,"operation":"read","maxBytes":1,"maxBytes":1}', '{"clipboardVersion":1,"operation":"write","text":null}']) assert.throws(() => clipboard.parseRequest(request));
  for (const result of ['{"clipboardVersion":1,"operation":"read"}', '{"clipboardVersion":1,"operation":"read","text":"🙂x"}', '{"clipboardVersion":1,"operation":"write"}', '{"clipboardVersion":1,"operation":"read","text":null,"grant":true}']) assert.throws(() => clipboard.parseResult(result, read));
});

test("standalone receipt parsing checks the caller's request and bound clients retain the original budget", async () => {
  const written = '{"clipboardVersion":1,"operation":"write"}';
  const pasted = '{"clipboardVersion":1,"operation":"read","text":"🧩"}';
  const write = { clipboardVersion: 1, operation: "write", text: "\ud800" };
  const read = { clipboardVersion: 1, operation: "read", maxBytes: 8193 };
  assert.throws(() => clipboard.parseResult(written, write), ClipboardValidationError);
  assert.throws(() => clipboard.parseResult(pasted, read), ClipboardValidationError);
  const client = clipboard.bind(async request => {
    assert.ok(Object.isFrozen(request));
    return { result: request.operation === "read" ? pasted : written };
  });
  await assert.rejects(client.read({ maxBytes: 3 }), { code: "clipboard_unavailable" });
  assert.equal(await client.read({ maxBytes: 4 }), "🧩");
  await assert.rejects(client.write(write.text), ClipboardValidationError);
  await client.write("🧩".repeat(2048));
});

test("clipboard client declarations cannot become server permissions", () => {
  const manifest = { formatVersion:1, name:"dev.test.clipboard", version:"0.1.1", apiVersion:1, target:"client", main:"plugin.js", permissions:[{ capability:"client.clipboard.read", scope:"self", purpose:"Paste when requested", required:false }] };
  assert.equal(plugins.parseManifest(JSON.stringify(manifest)).permissions[0].required, false);
  assert.throws(() => plugins.parseManifest(JSON.stringify({...manifest, target:"server"})));
  assert.throws(() => plugins.parseManifest(JSON.stringify({...manifest, permissions:[{...manifest.permissions[0], capability:"host.app.handle"}]})));
});

test("read/write send one request and preserve refusals and unknown writes without retry", async () => {
  let calls = 0;
  const client = clipboard.bind(async request => {
    calls++;
    return { result: JSON.stringify(request.operation === "read"
      ? { clipboardVersion:1, operation:"read", text:"synthetic" }
      : { clipboardVersion:1, operation:"write" }) };
  });
  assert.equal(await client.read(), "synthetic");
  await client.write("synthetic");
  assert.equal(calls, 2);
  const denied = clipboard.bind(async () => { calls++; return {error:"permission_denied"}; });
  await assert.rejects(denied.read(), error => error instanceof ClipboardError && error.code === "permission_denied");
  const failed = clipboard.bind(async () => { calls++; throw new Error("must not escape"); });
  await assert.rejects(failed.write("synthetic"), error => error.code === "clipboard_write_unknown" && !error.message.includes("escape"));
  assert.equal(calls, 4);
  const abort = new AbortController(); abort.abort();
  await assert.rejects(client.read({signal:abort.signal}), error => error.code === "clipboard_cancelled");
  assert.equal(calls, 4);
});
