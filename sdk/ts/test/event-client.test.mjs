import test from "node:test";
import assert from "node:assert/strict";
import { events } from "../dist/ekdys-sdk.js";

const input = { id: 1, revision: 1, inputRevision: 1, action: "append", value: "synthetic" };
const receipt = { version: 1, kind: "result", id: 1, status: "accepted", code: "memory_accepted", revision: 2 };

test("event delivery uses the selected route exactly once", async () => {
  for (const route of ["server", "peer"]) {
    const calls = [];
    const binding = name => async text => {
      calls.push(name);
      assert.deepEqual(JSON.parse(text), { version: 1, kind: "input", ...input });
      return JSON.stringify(receipt);
    };
    const transports = { server: binding("server"), peer: binding("peer") };
    const client = events.bind(route, transports);
    assert.deepEqual(await client.input(input), receipt);
    assert.deepEqual(calls, [route]);

    calls.length = 0;
    transports[route] = async () => { calls.push(route); throw new Error("private"); };
    await assert.rejects(events.bind(route, transports).input(input), { code: "event_result_unknown" });
    assert.deepEqual(calls, [route]);
  }
  assert.throws(() => events.bind("peer", { server: async () => "" }), { code: "event_route_unavailable" });
});

test("event delivery rejects other domains, identity fields and forged receipts", async () => {
  let calls = 0;
  const client = events.bind("peer", { peer: async () => { calls++; return JSON.stringify(receipt); } });
  for (const value of [{ ...input, kind: "data" }, { ...input, subject: "admin" }, { ...input, id: 0 }]) {
    await assert.rejects(client.input(value), { code: "event_request_invalid" });
  }
  assert.equal(calls, 0);
  for (const value of [{ ...receipt, id: 2 }, { ...receipt, code: "durable" }, { ...receipt, role: "admin" }]) {
    const forged = events.bind("server", { server: async () => JSON.stringify(value) });
    await assert.rejects(forged.input(input), { code: "event_result_unknown" });
  }
});

test("request snapshots reject accessors and hidden fields before transport", async () => {
  let calls = 0, getters = 0;
  const client = events.bind("server", {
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
