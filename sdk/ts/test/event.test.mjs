import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";
import test from "node:test";
import {parseEventView} from "../dist/ekdys-sdk.js";

const root = new URL("../../../", import.meta.url);
const read = path => readFile(new URL(path, root), "utf8");

test("event view shared fixtures validate exact fields and byte budgets", async () => {
  for (const fixture of JSON.parse(await read("tests/fixtures/event-views.json"))) {
    if (fixture.valid) assert.doesNotThrow(() => parseEventView(fixture.text), fixture.name);
    else assert.throws(() => parseEventView(fixture.text), undefined, fixture.name);
  }
});

test("event view input semantics require an explicit supported input binding", () => {
  const view = {inputBinding: "view", text: "Synthetic", input: {id: "send", label: "Send", maxBytes: 512}, items: []};
  for (const inputBinding of ["view", "declaration"]) {
    assert.deepEqual(parseEventView(JSON.stringify({...view, inputBinding})), {...view, inputBinding});
  }
  for (const inputBinding of [0, 3, "latest", null]) {
    assert.throws(() => parseEventView(JSON.stringify({...view, inputBinding})));
  }
  // The host owns the token in the WSS envelope; plugins cannot add one to a view.
  assert.throws(() => parseEventView(JSON.stringify({...view, inputBinding: "declaration", inputRevision: 1})));
});
