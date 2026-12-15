import assert from "node:assert/strict";
import vm from "node:vm";
import { parseWidgetSnapshot } from "../../../sdk/ts/dist/ekdys-sdk.js";

const routes = {
  openai: ["https://api.openai.com", "/v1/models", "/v1/responses", "bearer"],
  anthropic: ["https://api.anthropic.com", "/v1/models", "/v1/messages", "x-api-key"],
  deepseek: ["https://api.deepseek.com", "/models", "/chat/completions", "bearer"],
  google: ["https://generativelanguage.googleapis.com", "/v1beta/models", "/v1beta/models/{object}:generateContent", "x-goog-api-key"],
  custom: ["https://gateway.example", "/v1/models", "/v1/chat/completions", "bearer"],
};

const receipt = (body, truncated = false) => ({status: "ok", text: JSON.stringify({body, truncated})});

function catalog(provider, models, {more = false, limits = {}, truncated = false} = {}) {
  return receipt(provider === "google" ? {
    models: models.map(id => ({
      name: "models/" + id, supportedGenerationMethods: ["generateContent"], inputTokenLimit: limits[id],
    })),
    nextPageToken: more ? "next-page" : "",
  } : {
    data: models.map(id => ({id})), has_more: more,
  }, truncated);
}

function reply(provider, answer, tokens, truncated = false) {
  switch (provider) {
    case "openai":
      return receipt({
        status: "completed", output: [{type: "message", role: "assistant", content: [{type: "output_text", text: answer}]}],
        usage: {input_tokens: tokens},
      }, truncated);
    case "anthropic":
      return receipt({
        role: "assistant", stop_reason: "end_turn", content: [{type: "text", text: answer}],
        usage: {input_tokens: tokens - 20, cache_creation_input_tokens: 10, cache_read_input_tokens: 10},
      }, truncated);
    case "google":
      return receipt({
        candidates: [{finishReason: "STOP", content: {parts: [{text: "private reasoning", thought: true}, {text: answer}]}}],
        usageMetadata: {promptTokenCount: tokens},
      }, truncated);
    default:
      return receipt({
        choices: [{finish_reason: "stop", message: {role: "assistant", content: answer}}], usage: {prompt_tokens: tokens},
      }, truncated);
  }
}

function checkRequestBody(provider, request, model) {
  const marker = {$input: true};
  const body = request.body;
  assert.equal(request.mode, "send");
  assert(Buffer.byteLength(JSON.stringify(request)) <= 2048);
  assert.equal(JSON.stringify(body).match(/"\$input":true/gu).length, 1);
  if (provider === "openai") {
    assert.equal(body.model, model);
    assert.deepEqual(body.input, marker);
    assert.equal(body.store, false);
    assert.equal(body.max_output_tokens, 512);
  } else if (provider === "google") {
    assert.deepEqual(body.contents, [{role: "user", parts: [{text: marker}]}]);
    assert.equal(body.generationConfig.maxOutputTokens, 512);
  } else {
    assert.equal(body.model, model);
    assert.deepEqual(body.messages.at(-1), {role: "user", content: marker});
    assert.equal(body.max_tokens, 512);
  }
}

function loadWorkspace(script) {
  const context = vm.createContext(Object.create(null), {codeGeneration: { strings: false, wasm: false }});
  new vm.Script(script).runInContext(context, { timeout: 100 });
  const invoke = new vm.Script("JSON.stringify(handle(input))");
  function dispatch(state, event, granted = ["client.https.request"]) {
    context.input = {widgetVersion: 1, state, event, granted};
    const output = JSON.parse(invoke.runInContext(context, { timeout: 100 }));
    assert.equal(output.capability, "host.echo");
    if (output.payload.actionRejected) return output.payload;
    return parseWidgetSnapshot(JSON.stringify(output.payload));
  }
  return dispatch;
}

export function checkPreview(script) {
  const dispatch = loadWorkspace(script);
  let state = null;
  function render(action, value) {
    const event = action ? {action, value} : null;
    const next = dispatch(state, event, []);
    if (!event && state) assert.deepEqual(next.state, state);
    state = next.state;
    assert(next.view.actions.every(action => action.https === undefined));
    assert.equal(next.view.input?.https, undefined);
    return next.view;
  }

  render();
  const providers = render("settings").actions;
  const provider = providers.find(item => item.id !== "custom" && item.id !== "back");
  const models = render(provider.id).actions.filter(item => item.id.startsWith("select-model-"));
  assert(models.length > 0);
  render(models[0].id);
  const answer = render("ask", "Hello").text;
  assert.equal(answer, models[0].label + " · Hello");
  assert.equal(render().text, answer);
  assert.equal(render("history").page.type, "form");
}

export function checkWorkspace(script) {
  assert.doesNotMatch(script, /preview-small|preview-large/);
  const dispatch = loadWorkspace(script);
  const offline = dispatch(null, null, []);
  assert.deepEqual(offline.view.actions, []);
  assert.equal(offline.view.input, undefined);
  assert.match(offline.view.text, /HTTPS/);
  assert.match(offline.view.localizations.zh.text, /权限/);
  for (const [provider, [origin, listPath, binding, authentication]] of Object.entries(routes)) {
    let snap = dispatch(null,null);
    const act=(action,fields={})=>{snap=dispatch(snap.state,{action,...fields});};
    assert.equal(snap.view.page.type,"compose");
    assert.equal(snap.view.page.title,"AI Agent");
    assert.equal(snap.view.localizations.zh.labels["page.title"],"AI 助手");
    assert.equal(snap.view.localizations.zh.labels["action.settings"],"选择提供方");
    assert.equal(snap.view.localizations.zh.text,"想使用哪个模型？");
    for (const fields of [{page:{...snap.view.page,headerAction:"absent"}}, {settings:[]}]) {
      assert.throws(()=>parseWidgetSnapshot(JSON.stringify({...snap,view:{...snap.view,...fields}})));
    }
    assert.deepEqual(snap.view.actions.map(a=>a.id),["settings"]);
    assert.equal(snap.view.actions[0].https,undefined);
    act("settings");
    assert(snap.view.actions.some(a=>a.id==="custom"));
    assert.equal(snap.view.page.backAction,"back");
    assert.equal(snap.view.page.headerAction,undefined);
    act("back");
    assert.equal(snap.view.actions[0].https,undefined);
    act("settings");
    let configure = provider;
    if(provider==="custom"){
      act(provider);
      act("endpoint",{value:"https://bad.example?key=x"});
      assert.equal(snap.state.stage,"endpoint");
      act("endpoint",{value:"https://gateway.example:443/v1/"});
      configure = "configure";
    }
    const configAction = snap.view.actions.find(a=>a.id===configure);
    const configRequest = JSON.parse(configAction.https);
    assert.equal(configRequest.mode, "configure");
    assert.equal(configRequest.scope, provider);
    assert.equal(configRequest.recipient, origin + listPath);
    assert.equal(configRequest.binding, binding);
    assert.equal(configRequest.authentication, authentication);
    assert.equal(configRequest.body, undefined);
    assert.deepEqual(configRequest.headers, provider === "anthropic" ? {"anthropic-version":"2023-06-01"} : undefined);
    act(configure,{deviceResult:{status:"cancelled"}});
    assert.equal(snap.state.connection,null);
    assert.deepEqual(dispatch(snap.state,{action:configure,deviceResult:receipt({"bad":[]})}),{actionRejected:true});
    assert.deepEqual(dispatch(snap.state,{action:configure,deviceResult:catalog(provider,[])}),{actionRejected:true});
    const model = provider === "custom" ? "x".repeat(96) : "catalog-model";
    act(configure,{deviceResult:catalog(provider,[model,model,"secondary","third","fourth","fifth","sixth","seventh"], {
      more: provider !== "google", limits: {[model]:4080}, truncated: provider === "google",
    })});
    assert.equal(snap.state.stage,"models");
    const refreshRequest = JSON.parse(snap.view.actions.find(a=>a.id==="refresh-models").https);
    assert.deepEqual(refreshRequest, {...configRequest, mode: "read"});
    assert.equal(snap.view.localizations.zh.labels["action.refresh-models"], "刷新模型列表");
    const selected = snap.view.actions.find(a=>a.id==="select-model-0");
    assert.equal(selected.label, model);
    const selection = JSON.parse(selected.https);
    assert.equal(selection.mode, "select");
    assert.equal(selection.recipient, origin + binding.replace("{object}", model));
    assert.equal(selection.authentication, authentication);
    assert.equal(selection.headers, undefined);
    assert.equal(selection.body, undefined);
    assert.equal(selection.response, undefined);
    assert.deepEqual(dispatch(snap.state,{action:"select-model-6"}),{actionRejected:true});
    act("next-models");
    assert.equal(snap.view.actions.find(a=>a.id==="select-model-6").label,"seventh");
    act("previous-models");
    act("select-model-0",{deviceResult:{status:"ok"}});
    assert.equal(snap.view.input.id,"ask");
    assert.equal(snap.view.page.composerAction,"models");
    assert.equal(snap.view.actions.find(a=>a.id==="models").label,model);
    const firstRequest = snap.view.input.https;
    act("models");
    assert.equal(snap.view.page.type,"menu");
    assert.equal(snap.view.page.selectedAction,"select-model-0");
    act("select-model-1",{deviceResult:{status:"failed"}});
    assert.equal(snap.state.model,model);
    act("back");
    assert.equal(snap.view.input.https,firstRequest);
    const request = JSON.parse(firstRequest);
    assert.equal(request.recipient, selection.recipient);
    assert.equal(request.binding, binding);
    assert.equal(request.authentication, authentication);
    assert.deepEqual(request.headers, configRequest.headers);
    checkRequestBody(provider, request, model);
    act("ask",{value:"How?",deviceResult:reply(provider,"Reply with\n\nparagraphs",1020)});
    assert.equal(snap.view.text,"Reply with\n\nparagraphs");
    assert.equal(snap.view.page.composerStatus.progress,provider === "google" ? 2500 : undefined);
    assert.equal(snap.view.localizations.zh.labels["page.composer-status"],provider === "google" ?
      "上次输入：1020 / 4080 token（25%）" : "上次输入：1020 token");
    assert.equal(snap.view.localizations.zh.text,undefined);
    assert.equal(snap.view.localizations.zh.labels.input,"输入问题…");
    const firstModel = snap.view.page.detail + " · " + model;
    act("models");
    const beforeRefresh = snap.state;
    act("refresh-models",{deviceResult:{status:"failed",code:"https_rate_limited"}});
    assert.deepEqual(snap.state,beforeRefresh);
    assert.match(snap.view.page.notice,/rate limited/);
    act("refresh-models",{deviceResult:catalog(provider,[])});
    assert.deepEqual(snap.state,beforeRefresh);
    assert.match(snap.view.page.notice,/invalid or oversized/);
    act("refresh-models",{deviceResult:catalog(provider,["replacement"],{truncated:true})});
    assert.equal(snap.state.model,model);
    assert.equal(snap.view.page.selectedAction,undefined);
    assert.equal(snap.view.page.notice,"Model list refreshed.");
    act("refresh-models",{deviceResult:catalog(provider,["replacement"])});
    assert.equal(snap.state.model,model);
    assert.match(snap.view.page.notice,/omits the current model/);
    const updatedModels = [
      "match-one", "two", "match-three", "four", "match-five",
      "six", model, "match-eight", "nine", "match-ten", "eleven",
    ];
    act("refresh-models",{deviceResult:catalog(provider,updatedModels,{limits:{[model]:4080}})});
    assert.equal(snap.view.page.type,"menu");
    assert.equal(snap.view.page.selectedAction,"select-model-6");
    assert.equal(snap.state.modelPage,1);
    assert.equal(snap.state.inputTokens,1020);
    assert.deepEqual(snap.state.turns,beforeRefresh.turns);
    assert.equal(snap.view.actions.length,10);
    assert(snap.view.actions.some(a=>a.id==="next-models"));
    assert(snap.view.actions.some(a=>a.id==="previous-models"));
    assert.deepEqual(JSON.parse(snap.view.actions.find(a=>a.id==="refresh-models").https),refreshRequest);
    const beforeSearch = snap.state;
    const directoryActions = snap.view.actions;
    assert.equal(directoryActions.find(a=>a.id==="search-models").https,undefined);
    act("search-models");
    assert.equal(snap.view.page.type,"form");
    assert.equal(snap.view.page.backAction,"back-to-models");
    assert.equal(snap.view.input.id,"model-query");
    assert.equal(snap.view.input.https,undefined);
    act("model-query",{value:"missing"});
    assert.match(snap.view.text,/No matches/);
    assert.deepEqual(snap.view.actions.map(a=>a.id),["back-to-models"]);
    const emptySearch = snap.state;
    act("model-query",{value:"match/one"});
    assert.deepEqual(snap.state,emptySearch);
    assert.match(snap.view.page.notice,/Use letters/);
    act("model-query",{value:"  MaTcH-  "});
    assert.equal(snap.view.page.detail,"Matches for match-");
    assert.deepEqual(snap.view.actions.filter(a=>a.https).map(a=>a.id),[
      "select-model-0", "select-model-2", "select-model-4", "select-model-7",
    ]);
    assert.deepEqual(dispatch(snap.state,{action:"select-model-6",deviceResult:{status:"ok"}}),{actionRejected:true});
    assert.deepEqual(dispatch(snap.state,{action:"select-model-9",deviceResult:{status:"ok"}}),{actionRejected:true});
    act("next-models");
    assert.deepEqual(snap.view.actions.map(a=>a.id),["back-to-models","select-model-9","previous-models"]);
    assert.deepEqual(JSON.parse(snap.view.actions[1].https),{
      ...selection, label:"match-ten", recipient: origin + binding.replace("{object}", "match-ten"),
    });
    const fromSearch = dispatch(snap.state,{action:"select-model-9",deviceResult:{status:"ok"}});
    assert.equal(fromSearch.state.model,"match-ten");
    assert.equal(fromSearch.state.modelSearch,undefined);
    assert.equal(JSON.parse(fromSearch.view.input.https).recipient,origin + binding.replace("{object}", "match-ten"));
    act("back-to-models");
    assert.deepEqual(snap.state,beforeSearch);
    assert.deepEqual(snap.view.actions,directoryActions);
    act("back");
    assert.equal(snap.view.input.https,firstRequest);
    assert.equal(snap.view.text,"Reply with\n\nparagraphs");
    act("settings");act("custom");act("previous");act("back");
    assert.equal(snap.view.text,"Reply with\n\nparagraphs");
    assert.equal(snap.state.connection.provider,provider);
    act("ask",{value:"Another",deviceResult:{status:"unknown"}});
    assert.match(JSON.stringify(snap.view),/可能已计费/);
    act("ask",{value:"Stopped",deviceResult:{status:"cancelled"}});
    assert.match(snap.view.localizations.zh.labels["page.notice"],/已取消/);
    act("ask",{value:"Invalid reply",deviceResult:receipt({})});
    assert.match(snap.view.localizations.zh.labels["page.notice"],/无法显示/);
    const beforeHistory = snap.state;
    act("history");
    assert.deepEqual(snap.state,{...beforeHistory,stage:"history"});
    assert.equal(snap.view.page.headerAction,"new-question");
    assert.deepEqual(snap.view.actions.map(a=>a.id),["back","new-question","record-0"]);
    assert.equal(snap.view.actions.find(a=>a.id==="new-question").icon,"add");
    assert.deepEqual(snap.view.actions.find(a=>a.id==="record-0"),{id:"record-0",label:"How?"});
    const nextQuestion = dispatch(snap.state,{action:"new-question"});
    assert.deepEqual(nextQuestion.state,{...beforeHistory,showLatest:false});
    assert.equal(nextQuestion.view.input.https,firstRequest);
    assert.equal(nextQuestion.view.items.length,0);
    assert.deepEqual(dispatch(snap.state,{action:"record-1"}),{actionRejected:true});
    act("record-0");
    assert.equal(snap.view.page.detail, firstModel);
    assert.equal(snap.view.input, undefined);
    assert.equal(snap.view.items[0].text, "How?");
    assert.equal(snap.view.text,"Reply with\n\nparagraphs");
    act("history");
    act("back");
    assert.equal(snap.view.input.https, firstRequest);
    assert.equal(snap.view.items[0].text, "How?");
    act("new-question");
    assert.equal(snap.view.items.length, 0);
    assert.equal(snap.view.input.https, firstRequest);
    act("settings");
    const active = snap.state;
    assert.deepEqual(dispatch(active,{action:"openai",deviceResult:catalog("openai",[])}),{actionRejected:true});
    assert.equal(active.model, model);
    act("openai",{deviceResult:{status:"failed",code:"https_access_rejected"}});
    assert.equal(snap.state.model, model);
    assert.match(snap.view.page.notice,/rejected the access key/);
    act("openai",{deviceResult:catalog("openai",["different-model"])});
    act("select-model-0",{deviceResult:{status:"ok"}});
    const nextRequest = snap.view.input.https;
    assert.equal(JSON.parse(nextRequest).body.model,"different-model");
    act("history");
    assert.equal(snap.view.actions.find(a=>a.id==="record-0").label,"How?");
    act("record-0");
    assert.equal(snap.view.page.detail, firstModel);
    act("history");
    act("back");
    assert.equal(snap.view.input.https, nextRequest);
    const longQuestion = "📚".repeat(128);
    for (const value of ["A","B","C","D","E",longQuestion]) {
      act("ask",{value,deviceResult:reply("openai","OK",2040)});
      assert.equal(snap.view.input.https, nextRequest);
      assert.equal(snap.view.page.composerStatus.progress,undefined);
      assert.equal(snap.view.page.composerStatus.label,"Last input: 2040 tokens");
    }
    act("history");
    assert.deepEqual(snap.view.actions.filter(a=>a.id.startsWith("record-")).map(a=>a.label), [
      "📚".repeat(31) + "…", "E", "D", "C", "B",
    ]);
    assert.deepEqual(dispatch(snap.state,{action:"record-5"}),{actionRejected:true});
    act("record-0");
    assert.equal(snap.view.items[0].text, longQuestion);
    assert.deepEqual(dispatch(snap.state,{action:"configure"}),{actionRejected:true});
    act("history");
    act("back");
    act("ask",{value:"Clipped",deviceResult:reply("openai","📚".repeat(300),0,true)});
    assert(Buffer.byteLength(snap.view.text) <= 1024);
    assert(snap.view.text.endsWith(" …"));
    assert.equal(snap.view.page.composerStatus.label,"Last input: 0 tokens");
  }
}
