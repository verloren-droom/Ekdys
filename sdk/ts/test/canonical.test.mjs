import test from "node:test";
import assert from "node:assert/strict";
import { storage, events, media, peers, plugins } from "../dist/ekdys-sdk.js";

test("protocol identifiers revisions and error codes reject every trailing line terminator", () => {
  const manifest = {formatVersion:1,name:"dev.test.preview",version:"0.1.1",author:"Test Team",apiVersion:1,
    target:"server",main:"plugin.js",permissions:[]};
  const rejected = {version:1,kind:"upload_result",id:1,uploadId:0,status:"rejected",code:"permission_denied"};
  assert.deepEqual(storage.parseUploadResult(JSON.stringify(rejected)), rejected);
  for (const suffix of ["\n", "\r", "\r\n", "\u2028", "\u2029"]) {
    assert.throws(() => media.preview({ record: "image:one" + suffix, revision: "1", profile: "rgba" }));
    assert.throws(() => media.preview({ record: "image:one", revision: "1" + suffix, profile: "rgba" }));
    assert.throws(() => storage.request({ id: 1, revision: 1, inputRevision: 1, action: "preview" + suffix, value: "" }));
    assert.throws(() => plugins.parseManifest(JSON.stringify({...manifest,name:manifest.name+suffix})));
    assert.throws(() => plugins.parseManifest(JSON.stringify({...manifest,author:manifest.author+suffix})));
    assert.throws(() => peers.request({mode:"connect",peerSha256:"a".repeat(64),scope:"dev.test.preview"+suffix,data:new Uint8Array()}));
    assert.throws(() => storage.parseResult(JSON.stringify({version:1,kind:"data_result",id:1,status:"rejected",code:"permission_denied"+suffix})));
    assert.throws(() => storage.parseUploadResult(JSON.stringify({...rejected,code:rejected.code+suffix})));
    assert.throws(() => events.request({ operation: "lookup", id: 1, key: "a".repeat(32) + suffix }));
  }
  assert.equal(media.preview({ record: "image:one", revision: "9223372036854775807", profile: "rgba" }).revision, "9223372036854775807");
  assert.equal(plugins.parseManifest(JSON.stringify(manifest)).name, manifest.name);
});
