import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { runInNewContext } from "node:vm";
import { MAX_PEER_BYTES, createPeerClient, createWorkerPeerClient, createPeerRequest, parsePeerRequest, validatePeerRequest, parsePeerResult, parseManifest } from "../dist/ekdys-sdk.js";

const options = data => ({ mode:"connect", peerSha256:"a".repeat(64), scope:"dev.test.exchange", data });
test("worker peer conversion retains the ES2022 fallback for the complete bounded exchange", async () => {
  const source = await readFile(new URL("../../../tests/fixtures/plugins/peer-async-ts/plugin.js", import.meta.url), "utf8");
  for (const fallback of [false, true]) {
    const data = Uint8Array.from({length:MAX_PEER_BYTES}, (_, i) => i % 256);
    const request = createPeerRequest(options(data));
    const prelude = fallback ? "delete Uint8Array.prototype.toHex; delete Uint8Array.fromHex;" : "";
    const result = await runInNewContext(`${prelude}\n${source}\nhandle(${JSON.stringify(request)}, text => text);`);
    assert.equal(result.payloadHex, createPeerRequest(options(data.reverse())).payloadHex);
  }
});
test("isolated worker bridge awaits one exact request without ambient timers or retry", async () => {
  let calls=0;
  const client=createWorkerPeerClient(text=>{calls++;return text;});
  assert.deepEqual(await client.exchange(options(new Uint8Array([1,2]))),new Uint8Array([1,2]));
  await assert.rejects(client.exchange(options(new Uint8Array())),e=>e.code==="peer_binding_consumed");
  assert.equal(calls,1);
  for(const callback of [()=>"{broken",()=>{throw new Error("private");},text=>JSON.stringify({...JSON.parse(text),scope:"dev.test.other"})]) {
    await assert.rejects(createWorkerPeerClient(callback).exchange(options(new Uint8Array())),e=>e.code==="peer_exchange_unknown");
  }
});
test("peer messages bound binary data and bind exact peer, mode and purpose", () => {
  for (const length of [0, 3, MAX_PEER_BYTES]) {
    const bytes = Uint8Array.from({length}, (_,i) => i % 256);
    const request = createPeerRequest(options(bytes));
    assert.deepEqual(parsePeerRequest(JSON.stringify(request)), request);
    const snapshot = validatePeerRequest(request);
    assert.deepEqual(snapshot, request);
    assert.notEqual(snapshot, request);
    assert.deepEqual(parsePeerResult(JSON.stringify(request), request), bytes);
  }
  const request = createPeerRequest(options(new Uint8Array([0,128,255])));
  for (const change of [{mode:"listen"},{peerSha256:"b".repeat(64)},{scope:"dev.test.other"},{approved:true},{payloadHex:"AA"},{payloadHex:"0"},
    {payloadHex:"00\n"},{payloadHex:"0\n"},{payloadHex:"00\r\n"},{peerSha256:"a".repeat(64)+"\n"},{scope:"dev.test.exchange\n"}]) {
    assert.throws(() => parsePeerResult(JSON.stringify({...request,...change}),request));
  }
  assert.throws(() => createPeerRequest(options(new Uint8Array(MAX_PEER_BYTES+1))));
  assert.throws(() => parsePeerRequest(JSON.stringify(request).replace('"peerVersion":1','"peerVersion":1,"peerVersion":1')));
});
test("peer encoding uses the captured intrinsic and rejects trailing whitespace", () => {
  const bytes = new Uint8Array([0, 128, 255]);
  bytes.toHex = () => { throw new Error("input hook must not run"); };
  assert.equal(createPeerRequest(options(bytes)).payloadHex, "0080ff");
  const request = createPeerRequest(options(bytes));
  for (const payloadHex of ["\n", "0\n", "00\n", "00\r", "00\u2028", "00\u2029"]) {
    assert.throws(() => validatePeerRequest({...request, payloadHex}), e => e.code === "peer_request_invalid");
  }
});
test("decoded peer requests snapshot own data fields and reject changing accessors", () => {
  const original = createPeerRequest(options(new Uint8Array([1, 2, 3])));
  const snapshot = validatePeerRequest(original);
  original.peerSha256 = "b".repeat(64);
  original.payloadHex = "ff";
  assert.equal(snapshot.peerSha256, "a".repeat(64));
  assert.equal(snapshot.payloadHex, "010203");
  let reads = 0;
  const changing = {...snapshot};
  Object.defineProperty(changing, "peerSha256", {enumerable:true, get() { reads++; return reads === 1 ? "a".repeat(64) : "b".repeat(64); }});
  assert.throws(() => validatePeerRequest(changing), e => e.code === "peer_request_invalid");
  assert.equal(reads, 0);
  for (const value of [null, [], {...snapshot, approved:true}, {...snapshot, payloadHex:"AA"}, {...snapshot, peerVersion:2}, {...snapshot, mode:"other"}, {...snapshot, scope:"invalid"}, {...snapshot, payloadHex:"aa".repeat(MAX_PEER_BYTES+1)}]) {
    assert.throws(() => validatePeerRequest(value));
  }
  const inherited = Object.create(snapshot);
  assert.throws(() => validatePeerRequest(inherited));
  assert.throws(() => parsePeerRequest(JSON.stringify(snapshot).replace('"peerVersion":1','"peerVersion":1,"peerVersion":1')));
});
test("peer declarations are optional, self scoped and client only", () => {
  const manifest = {formatVersion:1,id:"dev.test.peer",version:"0.1.1",publisher:"dev.test",apiVersion:1,target:"client",entry:"plugin.js",permissions:[]};
  for (const capability of ["client.peer.connect","client.peer.listen"]) {
    const permission = {capability,scope:"self",purpose:"Exchange selected data",required:false};
    assert.equal(parseManifest(JSON.stringify({...manifest,permissions:[permission]})).permissions[0].capability,capability);
    for (const change of [{target:"server"},{permissions:[{...permission,required:true}]},{permissions:[{...permission,scope:"*"}]}]) {
      assert.throws(() => parseManifest(JSON.stringify({...manifest,permissions:[permission],...change})));
    }
  }
});
test("one peer call snapshots data, requests consent through Host and never replays unknown", async () => {
  let calls = 0;
  const data = new Uint8Array([0,128,255]);
  const client = createPeerClient(async request => {
    calls++; data.fill(0);
    assert.ok(Object.isFrozen(request));
    return {result:JSON.stringify(request)};
  });
  assert.deepEqual(await client.exchange(options(data)),new Uint8Array([0,128,255]));
  for (const response of [{error:"permission_denied"},{error:"secret text"},{result:"{}"},{result:"{}",error:"permission_denied"}]) {
    const client = createPeerClient(async () => {calls++;return response;});
    await assert.rejects(client.exchange(options(data)),e=>e.code===(response.error==="permission_denied" && !response.result?"permission_denied":"peer_exchange_unknown"));
  }
  for (const code of ["peer_revocation_reference_invalid", "peer_revocation_reference_mismatch", "peer_revocation_invalid",
    "peer_device_reference_invalid", "peer_device_proof_invalid", "peer_device_certificate_mismatch",
    "peer_device_required", "peer_device_mismatch", "peer_device_rollback"]) {
    const refused = createPeerClient(async () => {calls++;return {error:code};});
    await assert.rejects(refused.exchange(options(data)),e=>e.code===code);
  }
  const thrown = createPeerClient(async()=>{calls++;throw new Error("private detail");});
  await assert.rejects(thrown.exchange(options(data)),e=>e.code==="peer_exchange_unknown"&&!e.message.includes("private"));
  const abort = new AbortController();abort.abort();
  await assert.rejects(client.exchange({...options(data),signal:abort.signal}),e=>e.code==="peer_cancelled");
  assert.equal(calls,15);
  const later = new AbortController();
  const late = createPeerClient(async request=>{calls++;later.abort();return {result:JSON.stringify(request)};});
  await assert.rejects(late.exchange({...options(data),signal:later.signal}),e=>e.code==="peer_exchange_unknown");
  assert.equal(calls,16);
});

test("peer cancellation and total lifetime bound an uncooperative transport and reject late results", async () => {
  let calls = 0, forwarded;
  const hanging = createPeerClient(async (_request, signal) => {
    calls++; forwarded = signal; return await new Promise(() => {});
  });
  await assert.rejects(hanging.exchange({...options(new Uint8Array()),timeoutMs:10}), e => e.code === "peer_exchange_unknown");
  assert.equal(forwarded.aborted,true);
  const cancel = new AbortController();
  const pending = hanging.exchange({...options(new Uint8Array()),signal:cancel.signal});
  await Promise.resolve(); cancel.abort();
  await assert.rejects(pending,e=>e.code === "peer_exchange_unknown");
  assert.equal(forwarded.aborted,true);
  assert.equal(calls,2);
  for (const timeoutMs of [0,15001,NaN,1.5]) {
    await assert.rejects(hanging.exchange({...options(new Uint8Array()),timeoutMs}), e=>e.code === "peer_request_invalid");
  }
  assert.equal(calls,2);
});

test("peer replies reject accessors without invoking them and capture the original signal once", async () => {
  let reads = 0;
  for (const field of ["result","error"]) {
    const response = {};
    Object.defineProperty(response,field,{enumerable:true,get(){reads++;return "permission_denied";}});
    await assert.rejects(createPeerClient(async()=>response).exchange(options(new Uint8Array())), e=>e.code === "peer_exchange_unknown");
  }
  assert.equal(reads,0);
  const controller = new AbortController();
  const input = {...options(new Uint8Array())};
  Object.defineProperty(input,"signal",{get(){reads++;return controller.signal;}});
  assert.deepEqual(await createPeerClient(async request=>({result:JSON.stringify(request)})).exchange(input),new Uint8Array());
  assert.equal(reads,1);
});
