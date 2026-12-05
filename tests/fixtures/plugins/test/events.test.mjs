import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { parseEventView } from "../../../../sdk/ts/dist/ekdys-sdk.js";

async function loadChatFixture() {
  const script = await readFile(new URL("../chat-ts/plugin.js", import.meta.url), "utf8");
  const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
  new vm.Script(script).runInContext(context, { timeout: 100 });
  const invoke = new vm.Script("JSON.stringify(handle(input))");
  return input => {
    context.input = input;
    return JSON.parse(invoke.runInContext(context, { timeout: 100 }));
  };
}

test("synthetic chat retains bounded state and discloses the reply identity", async () => {
  const invoke = await loadChatFixture();
  let output = invoke({eventVersion:1,state:null,event:null});
  parseEventView(JSON.stringify(output.view));
  assert.equal(output.view.inputBinding, "declaration", "chat explicitly declares append input independent of its list");
  for (let n=1;n<=40;n++) {
    output = invoke({eventVersion:1,state:output.state,event:{id:n,source:"subject:1",object:"main",kind:"input",action:"send",value:"synthetic",depth:0,causation:null}});
  }
  assert.equal(output.state.messages.length,16);
  assert.equal(output.view.items[0].id,"m25");
  assert.equal(output.events[0].topic,"message");
  output = invoke({eventVersion:1,state:output.state,event:{id:41,source:"dev.ekdys.autoreply",object:"main",kind:"invoke",action:"send",value:"synthetic reply",depth:1,causation:40}});
  assert.match(output.view.items.at(-1).text,/^dev\.ekdys\.autoreply:/u);
  assert.throws(() => invoke({eventVersion:1,state:output.state,event:{object:"main",action:"send",value:" "}}));
  assert.throws(() => invoke({eventVersion:1,state:output.state,event:{object:"main",action:"send",value:"x\n"}}));
});

test("synthetic chat retains sixteen full escaped messages and recovers from domain rejection", async () => {
  const invoke = await loadChatFixture();
  const bytes = value => Buffer.byteLength(JSON.stringify(value));
  let output = invoke({eventVersion:1,state:null,event:null});
  let eventId = 1;
  const send = (value, source = "subject:1") => {
    assert.ok(Buffer.byteLength(value) <= output.view.input.maxBytes,
      "the real host owns public input admission; this VM fixture supplies admitted inputs");
    const next = invoke({eventVersion:1,state:output.state,event:{id:++eventId,source,
      object:"main",kind:"input",action:"send",value,depth:0,causation:null}});
    parseEventView(JSON.stringify(next.view));
    assert.ok(bytes(next.state) <= 20_480);
    assert.ok(bytes(next.view) <= 20_480);
    assert.ok(bytes(next) <= 45_056);
    output = next;
    return next;
  };
  for (let index = 0; index < 16; index++) {
    const value = (index % 2 === 0 ? '"' : "\\").repeat(512);
    assert.equal(Buffer.byteLength(value), 512);
    send(value, `subject:${index % 2 + 1}`);
    assert.equal(output.state.messages.length, index + 1);
  }
  assert.deepEqual(output.view.items.map(item => item.id),
    Array.from({length:16}, (_, index) => `m${index + 2}`));
  const mixed = "中🙂\"\\a".repeat(51) + "ab";
  assert.equal(Buffer.byteLength(mixed), 512);
  send(mixed, "subject:2");
  assert.equal(output.state.messages.length, 16);
  assert.deepEqual(output.view.items.map(item => item.id),
    Array.from({length:16}, (_, index) => `m${index + 3}`));
  assert.ok(output.view.items.at(-1).text === `subject:2: ${mixed}`);
  const committed = JSON.stringify(output);
  assert.throws(() => send(" \u3000\ufeff "), /invalid_chat_input/);
  assert.ok(JSON.stringify(output) === committed, "a failed handler does not replace accepted fixture state");
  send("新的合成消息🙂");
  assert.equal(output.state.messages.length, 16);
  assert.ok(output.view.items.at(-1).text === "subject:1: 新的合成消息🙂");
  // A 513-byte value belongs to the host's maxBytes check, not to this app's
  // domain rules. No invocation is made or host rejection claimed by this VM test.
  assert.equal(Buffer.byteLength("🙂".repeat(128) + "a"), 513);
  assert.equal(output.view.input.maxBytes, 512);
});
