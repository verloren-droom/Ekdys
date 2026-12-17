import test from "node:test";
import assert from "node:assert/strict";
import { createDataRequest, createEventLookup, createMediaPreview, createPeerRequest, parseManifest,
  parseDataResult, parseRecordUploadResult } from "../dist/ekdys-sdk.js";

test("protocol identifiers revisions and error codes reject every trailing line terminator", () => {
  const manifest = {formatVersion:1,name:"dev.test.preview",version:"0.1.1",author:"Test Team",apiVersion:1,
    target:"server",main:"plugin.js",permissions:[]};
  const rejected = {version:1,kind:"upload_result",id:1,uploadId:0,status:"rejected",code:"permission_denied"};
  assert.deepEqual(parseRecordUploadResult(JSON.stringify(rejected)), rejected);
  for (const suffix of ["\n", "\r", "\r\n", "\u2028", "\u2029"]) {
    assert.throws(() => createMediaPreview("image:one" + suffix, "1", "rgba"));
    assert.throws(() => createMediaPreview("image:one", "1" + suffix, "rgba"));
    assert.throws(() => createDataRequest({ id: 1, revision: 1, inputRevision: 1, action: "preview" + suffix, value: "" }));
    assert.throws(() => parseManifest(JSON.stringify({...manifest,name:manifest.name+suffix})));
    assert.throws(() => parseManifest(JSON.stringify({...manifest,author:manifest.author+suffix})));
    assert.throws(() => createPeerRequest({mode:"connect",peerSha256:"a".repeat(64),scope:"dev.test.preview"+suffix,data:new Uint8Array()}));
    assert.throws(() => parseDataResult(JSON.stringify({version:1,kind:"data_result",id:1,status:"rejected",code:"permission_denied"+suffix})));
    assert.throws(() => parseRecordUploadResult(JSON.stringify({...rejected,code:rejected.code+suffix})));
    assert.throws(() => createEventLookup(1, "a".repeat(32) + suffix));
  }
  assert.equal(createMediaPreview("image:one", "9223372036854775807", "rgba").revision, "9223372036854775807");
  assert.equal(parseManifest(JSON.stringify(manifest)).name, manifest.name);
});
