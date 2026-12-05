// Synthetic integration controller. Secrets arrive only on inherited socket fd0.
import { readSync, writeSync } from "node:fs";
import assert from "node:assert/strict";
import { createPeerBinding } from "../../bindings/peer.mjs";
import { createPeerClient, createPeerRequest } from "../../../../sdk/ts/dist/ekdys-sdk.js";
const [cli, packageDir, mode, address, peerSha256, crlSha256, packageSha256, scenario, recordPath, recordSha256, deviceKey, deviceRevision] = process.argv.slice(2);
function read(length) {
  const bytes = Buffer.alloc(length);
  for (let offset = 0; offset < length;) {
    const count = readSync(0, bytes, offset, length - offset, null);
    if (!count) throw new Error("test_channel_eof");
    offset += count;
  }
  return bytes;
}
function write(bytes) { for (let offset = 0; offset < bytes.length;) offset += writeSync(0, bytes, offset); }
function frame(tag, body) {
  const header = Buffer.alloc(5); header[0] = tag; header.writeUInt32BE(body.length, 1);
  write(header); write(body);
}
const header = read(20), fields = Array.from({length:5}, (_, i) => read(header.readUInt32BE(4 * i)));
const [roots, crls, chain, key, data] = fields;
const abort = new AbortController();
let approvals = 0, ready = false;
const binding = createPeerBinding({
  cli, packageDir, plugin:"dev.ekdys.peer", packageSha256, mode, address,
  serverName:mode === "connect" ? "peer.ekdys.test" : null, peerSha256, crlSha256,
  scope:"dev.ekdys.peer", ...(recordPath ? {record:{path:recordPath,profile:"1".repeat(64),sha256:recordSha256,key}} : {material:{roots,crls,chain,key}}),
  device:deviceKey ? {publicKey:deviceKey,certificateRevision:deviceRevision} : null,
  ...(scenario === "expired-approval" ? { timeoutMs:150 } : {}),
  approve: scenario === "no-ui" ? undefined : async description => {
    approvals++; assert.ok(Object.isFrozen(description));
    if (deviceKey) { assert.ok(Object.isFrozen(description.device));assert.equal(description.device.publicKey,deviceKey);assert.equal(description.device.certificateRevision,deviceRevision); }
    assert.equal(description.plugin,"dev.ekdys.peer");
    assert.equal(description.bytes,data.length);
    if (scenario === "deny") return false;
    if (scenario === "expired-approval") return await new Promise(() => {});
    return true;
  },
  onReady: ({address}) => {
    ready = true;
    const [ip,port] = address.split(":"), bytes = Buffer.alloc(7);
    bytes[0] = 2; bytes.set(ip.split(".").map(Number),1); bytes.writeUInt16BE(Number(port),5);
    write(bytes);
    if (scenario === "abort-listen") abort.abort();
  },
});
// The adapter owns its clearing snapshot; later caller mutations cannot change
// the accepted TLS identity or record root.
for (const buffer of [roots,crls,chain,key]) buffer.fill(0);
const options = { mode, peerSha256, scope:"dev.ekdys.peer", data, signal:abort.signal };
try {
  const client = createPeerClient(binding.exchange);
  // A target mismatch never consumes the original selected binding.
  assert.deepEqual(await binding.exchange({...createPeerRequest(options), peerSha256:"0".repeat(64)}), {error:"peer_selection_mismatch"});
  if (scenario === "normal") {
    const result = await client.exchange(options);
    frame(3, result); result.fill(0);
    assert.equal(approvals,1); assert.ok(ready);
  } else {
    const expected = scenario === "deny" ? "permission_denied" : scenario === "no-ui" ? "interaction_required" : scenario === "revoked" ? "peer_pairing_revoked" : "peer_exchange_unknown";
    await assert.rejects(client.exchange(options), e => e.code === expected);
    assert.equal(ready, scenario === "abort-listen");
    if (scenario === "device-mismatch") assert.equal(approvals,0);
    frame(8,Buffer.from(expected));
  }
  assert.deepEqual(await binding.exchange(createPeerRequest(options)), {error:"peer_binding_consumed"});
} finally { await binding.close(); fields.forEach(b => b.fill(0)); }
