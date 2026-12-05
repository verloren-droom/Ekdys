import test from "node:test";
import assert from "node:assert/strict";
import {createEventClient} from "../dist/ekdys-sdk.js";
const input={version:1,kind:"input",id:1,revision:1,inputRevision:1,action:"append",value:"synthetic"};
const receipt={version:1,kind:"result",id:1,status:"accepted",code:"memory_accepted",revision:2};
test("one selected event route and original request, with no automatic fallback",async()=>{
  for(const route of ["server","peer"]) {
    const calls=[];
    const binding=name=>async text=>{calls.push(name);assert.deepEqual(JSON.parse(text),input);return JSON.stringify(receipt);};
    const client=createEventClient(route,{server:binding("server"),peer:binding("peer")});
    assert.deepEqual(await client.input(input),receipt);
    assert.deepEqual(calls,[route]);
    let fallback=0,attempts=0;
    const failed=createEventClient(route,{[route]:async()=>{attempts++;throw Error("private");},[route==="peer"?"server":"peer"]:async()=>{fallback++;return JSON.stringify(receipt);}});
    await assert.rejects(failed.input(input),error=>error.code==="event_result_unknown");
    assert.equal(attempts,1);assert.equal(fallback,0);
  }
  assert.throws(()=>createEventClient("peer",{server:async()=>""}));
});
test("shared event client rejects other domains, identity fields and forged receipts",async()=>{
  let calls=0;
  const client=createEventClient("peer",{peer:async()=>{calls++;return JSON.stringify(receipt);}});
  for(const value of [{...input,kind:"data"},{...input,subject:"admin"},{...input,id:0}]) await assert.rejects(client.input(value));
  assert.equal(calls,0);
  for(const value of [{...receipt,id:2},{...receipt,code:"durable"},{...receipt,role:"admin"}]) {
    await assert.rejects(createEventClient("server",{server:async()=>JSON.stringify(value)}).input(input),error=>error.code==="event_result_unknown");
  }
});

test("request snapshots reject accessors and hidden fields before transport", async () => {
  let calls = 0, getters = 0;
  const client = createEventClient("server", {
    server: async () => { calls++; return JSON.stringify(receipt); },
  });
  const accessor = { ...input, get value() { getters++; return "changed"; } };
  const hidden = Object.defineProperty({ ...input }, "subject", { value: "admin" });
  const symbol = { ...input, [Symbol("authority")]: true };
  for (const request of [accessor, hidden, symbol, { ...input, version: 2 }]) {
    await assert.rejects(client.input(request), error => error.code === "event_request_invalid");
  }
  assert.equal(getters, 0);
  assert.equal(calls, 0);
  assert.deepEqual(await client.input(input), receipt);
  assert.equal(calls, 1);
});
