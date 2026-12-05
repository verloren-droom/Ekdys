// No network or real credentials. A supervised synthetic CLI corrupts framing
// after approval; complete success/EOF/exit and direct-child reclamation matter.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, writeFile, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHash } from "node:crypto";
import { performance } from "node:perf_hooks";
import { createPeerBinding } from "../../bindings/peer.mjs";
const hash = b => createHash("sha256").update(b).digest("hex");
const request = Object.freeze({peerVersion:1,mode:"listen",peerSha256:"a".repeat(64),scope:"dev.ekdys.peer",payloadHex:"00ff"});

async function fixture(mode, device = null) {
  const path = await mkdtemp(join(tmpdir(),"ekdys-peer-adapter-"));
  const cli = join(path,"cli.mjs"), pidPath = join(path,"pid");
  const crls = Buffer.from("synthetic crl"), crlSha256 = hash(crls);
  await writeFile(cli,`#!${process.execPath}
import {readSync,writeSync,writeFileSync} from 'node:fs';
writeFileSync(${JSON.stringify(pidPath)},String(process.pid));
const fault=${JSON.stringify(mode)};
function read(n){const b=Buffer.alloc(n);for(let o=0;o<n;){const c=readSync(0,b,o,n-o);if(!c)process.exit(0);o+=c;}return b;}
function frame(tag,b){const h=Buffer.alloc(5);h[0]=tag;h.writeUInt32BE(b.length,1);writeSync(1,h);writeSync(1,b);}
let r;
if(${device !== null}){read(32);r=JSON.parse(read(read(4).readUInt32BE(0)));}
else {const h=read(20),fields=Array.from({length:5},(_,i)=>read(h.readUInt32BE(4*i)));r=JSON.parse(fields[4]);}
const d={plugin:'dev.ekdys.peer',packageSha256:'b'.repeat(64),crlSha256:${JSON.stringify(crlSha256)},address:'127.0.0.1:0',serverName:null,device:${JSON.stringify(device)},account:null,purpose:'Synthetic exchange',mode:'listen',peerSha256:r.peerSha256,scope:r.scope,bytes:2,payloadSha256:${JSON.stringify(hash(Buffer.from([0,255])))}};
if(fault==='changed-device')d.device={publicKey:'c'.repeat(64),certificateRevision:'1'};
if(fault==='missing-device')delete d.device;
if(fault==='extra-device')d.device.extra=true;
let text=JSON.stringify(d);
if(fault==='duplicate')text=text.replace('"bytes":2','"bytes":2,"bytes":2');
if(fault==='changed-body')d.payloadSha256='c'.repeat(64),text=JSON.stringify(d);
frame(4,Buffer.from(text));writeSync(1,Buffer.alloc(32,7));read(32);
writeSync(1,Buffer.from([2,127,0,0,1,0x30,0x39]));
if(fault==='partial'){writeSync(1,Buffer.from([5,0]));process.exit(0);}
if(fault==='oversize'){writeSync(1,Buffer.from([5,0,1,0,1]));process.exit(0);}
frame(5,Buffer.from(JSON.stringify(r)));
if(fault==='trailing')writeSync(1,Buffer.from([9]));
process.exit(fault==='nonzero'?1:0);
`,{mode:0o700});
  const config = {cli,packageDir:path,plugin:"dev.ekdys.peer",packageSha256:"b".repeat(64),mode:"listen",address:"127.0.0.1:0",peerSha256:request.peerSha256,scope:request.scope,crlSha256,
    material:{roots:Buffer.from("synthetic root"),crls,chain:Buffer.from("synthetic chain"),key:Buffer.from("synthetic key")},timeoutMs:2000};
  if (device) {delete config.material;config.device={...device};config.record={path:join(path,"record"),profile:"d".repeat(64),sha256:"e".repeat(64),key:Buffer.alloc(32,7)};}
  async function reaped() {
    const pid = Number(await readFile(pidPath,"utf8"));
    assert.throws(()=>process.kill(pid,0),e=>e.code === "ESRCH");
  }
  return {config,reaped,cleanup:()=>rm(path,{recursive:true,force:true})};
}

test("trusted adapter rejects corrupt framing/consent/exit, clears a single use and reaps", async () => {
  for (const fault of ["duplicate","changed-body","partial","oversize","trailing","nonzero","normal"]) {
    const f = await fixture(fault);
    let approvals = 0;
    const binding = createPeerBinding({...f.config,approve:()=>{approvals++;return true;}});
    try {
      const response = await binding.exchange(request);
      if (fault === "normal") assert.equal(response.result,JSON.stringify(request));
      else assert.deepEqual(response,{error:"peer_exchange_unknown"},fault);
      assert.equal(approvals,["duplicate","changed-body"].includes(fault)?0:1,fault);
      assert.deepEqual(await binding.exchange(request),{error:"peer_binding_consumed"});
      await f.reaped();
    } finally {await binding.close();await f.cleanup();}
  }
});

test("device selection is snapshotted and approved only on exact immutable identity", async () => {
  const selected = {publicKey:"d".repeat(64), certificateRevision:"18446744073709551615"};
  for (const fault of ["normal", "changed-device", "missing-device", "extra-device"]) {
    const f = await fixture(fault, selected);
    let approvals = 0;
    const binding = createPeerBinding({...f.config,approve:description=>{
      approvals++;assert.ok(Object.isFrozen(description.device));assert.deepEqual(description.device,selected);return true;
    }});
    f.config.device.publicKey="c".repeat(64);f.config.device.certificateRevision="1";
    try {
      const response=await binding.exchange(request);
      if(fault==="normal"){assert.equal(response.result,JSON.stringify(request));assert.equal(approvals,1);}
      else {assert.deepEqual(response,{error:"peer_exchange_unknown"});assert.equal(approvals,0);}
      await f.reaped();
    } finally {await binding.close();await f.cleanup();}
  }
});

test("device references reject malformed or accessor selections before creating a process", async () => {
  const f = await fixture("normal", {publicKey:"d".repeat(64),certificateRevision:"1"});
  try {
    for(const revision of ["0","01","+1","18446744073709551616",1]) {
      assert.throws(()=>createPeerBinding({...f.config,device:{publicKey:"d".repeat(64),certificateRevision:revision}}),e=>e.code==="peer_binding_invalid");
    }
    let calls=0;
    const device={certificateRevision:"1"};Object.defineProperty(device,"publicKey",{enumerable:true,get(){calls++;return "d".repeat(64);}});
    assert.throws(()=>createPeerBinding({...f.config,device}),e=>e.code==="peer_binding_invalid");assert.equal(calls,0);
  } finally {await f.cleanup();}
});

test("closing during approval refuses a later true and waits for the CLI terminal state", async () => {
  const f = await fixture("normal");
  let entered, late;
  const approval = new Promise(resolve=>{entered=resolve;});
  const binding = createPeerBinding({...f.config,approve:()=>{entered();return new Promise(resolve=>{late=resolve;});}});
  try {
    const pending = binding.exchange(request);
    await approval;
    await binding.close();
    late(true);
    assert.deepEqual(await pending,{error:"peer_exchange_unknown"});
    await f.reaped();
  } finally {await binding.close();await f.cleanup();}
});

test("undelivered timers cannot allow expired consent and ready failures remain unknown", async context => {
  const now = performance.now.bind(performance);
  let elapsed = 0;
  context.mock.method(performance, "now", () => now() + elapsed);
  for (const fault of ["late-consent","ready-error"]) {
    elapsed = 0;
    const f = await fixture("normal");
    let ready = false, approvalEntered = false;
    const binding = createPeerBinding({...f.config,
      approve:()=>{
        approvalEntered = true;
        if (fault === "late-consent") {
          // Expire the monotonic clock inside approval while the real timer
          // is still pending. Avoid assuming process startup completes in
          // 500ms or burning CPU just to delay timer delivery under parallel load.
          elapsed += f.config.timeoutMs + 1;
        }
        return true;
      },
      onReady:()=>{ ready=true; throw Object.assign(new Error("synthetic callback"),{code:"permission_denied"}); },
    });
    try {
      assert.deepEqual(await binding.exchange(request),{error:"peer_exchange_unknown"});
      assert.equal(approvalEntered,true);
      assert.equal(ready,fault === "ready-error");
      await f.reaped();
    } finally {await binding.close();await f.cleanup();}
  }
});
