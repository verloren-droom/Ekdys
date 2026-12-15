import {
  displayTitle, formatMessage, languageAlternatives, languageMessages, utf8Bytes, validUnicode,
  type DeviceResult, type LanguageTable, type WidgetAction, type WidgetHandler,
  type WidgetLocalization, type WidgetSnapshot, type WidgetView,
} from "../../../../sdk/ts/dist/ekdys-sdk.js";
import {
  catalogRequest, modelRequest, providerIds, providerName, readCatalog, readReply, readResponse, validGateway,
  type Catalog, type Connection, type Model, type Provider,
} from "./providers.js";
type Messages = (typeof import("./languages/en.json"))["messages"];
declare const EKDYS_LANGUAGES: LanguageTable<Messages>;
declare const EKDYS_PREVIEW: boolean;
type Notice = keyof Messages;
type Stage = "offline" | "workspace" | "history" | "record" | "settings" | "endpoint" | "credential" | "models";
type Turn = {question: string; answer: string; model: Model};
type State = {
  stage: Stage;
  connection: Connection | null;
  model: string | null;
  catalog: Catalog | null;
  draftUrl: string | null;
  modelPage: number;
  modelSearch?: {query: string; page: number};
  inputTokens: number | null;
  turns: Turn[];
  showLatest: boolean;
  recordIndex?: number;
};

const MAX_TURNS = 5;
const MODELS_PER_PAGE = 4;
const MODEL_QUERY_BYTES = 96;
const QUESTION_BYTES = 512;
const initial: State = {
  stage: "workspace", connection: null, model: null, catalog: null, draftUrl: null, modelPage: 0,
  inputTokens: null,
  turns: [], showLatest: false,
};
const recordActionId = (index: number) => `record-${index}`;
const modelActionId = (index: number) => `select-model-${index}`;
const providerLabel = (provider: Provider, text: Messages) =>
  provider === "custom" ? text.customGateway : providerName(provider);
const modelLabel = (model: Model, text: Messages) => `${providerLabel(model.provider, text)} · ${model.model}`;

function inputUsage(state: State, text: Messages) {
  const {inputTokens, model, catalog} = state;
  if (inputTokens === null) return {label: text.usageUnavailable};
  const limit = model && catalog?.limits && Object.hasOwn(catalog.limits, model)
    ? catalog.limits[model] : undefined;
  if (!limit) return {label: formatMessage(text.usageCount, { tokens: inputTokens })};
  const percentage = Math.round(inputTokens / limit * 100);
  return {
    label: formatMessage(text.usageRatio, { tokens: inputTokens, limit, percent: percentage }),
    progress: Math.min(10_000, Math.round(inputTokens / limit * 10_000)),
  };
}

function modelResults(state: State) {
  const search = state.modelSearch;
  const page = search?.page ?? state.modelPage;
  const offset = page * MODELS_PER_PAGE;
  const end = offset + MODELS_PER_PAGE;
  const visible: [number, string][] = [];
  let matches = 0;
  for (const [index, model] of state.catalog!.models.entries()) {
    if (search && (!search.query || !model.toLowerCase().includes(search.query))) continue;
    if (matches === end) return {visible, hasPrevious: page > 0, hasNext: true};
    if (matches >= offset) visible.push([index, model]);
    matches++;
  }
  return {
    visible,
    hasPrevious: page > 0,
    hasNext: false,
  };
}

function catalogPage(modelIndex: number): number {
  return Math.floor(Math.max(0, modelIndex) / MODELS_PER_PAGE);
}

function questionLabel(question: string, index: number, text: Messages): string {
  let preview = question;
  if (utf8Bytes(question) > 128) {
    let prefix = "";
    let bytes = 0;
    for (const character of question) {
      bytes += utf8Bytes(character);
      if (bytes > 125) break;
      prefix += character;
    }
    preview = `${prefix.trimEnd()}…`;
  }
  return displayTitle(preview) ? preview : formatMessage(text.questionNumber, { number: index + 1 });
}

function renderView(state: State, text: Messages, notice?: Notice): WidgetView {
  if (state.stage === "offline") return {page: {type: "compose", title: text.title}, text: text.denied, actions: []};
  const {stage, connection, model} = state;
  const profile = connection && model ? {...connection, model} : null;
  const back = {id: "back", label: text.backToWorkspace};
  const previous = {id: "previous", label: text.previous};
  const history: WidgetAction = {id: "history", label: text.recentQuestions, icon: "history"};
  const newQuestion: WidgetAction = {id: "new-question", label: text.newQuestion, icon: "add"};
  let view: WidgetView;
  switch (stage) {
    case "workspace": {
      const page = {type: "compose" as const, title: text.title};
      const settings: WidgetAction = {
        id: "settings", label: profile ? text.modelSettings : text.chooseProvider, icon: "tune",
      };
      const models = {id: "models", label: model ?? text.chooseModel};
      const current = state.showLatest ? state.turns[0] : undefined;
      view = profile ? {
        page: {...page, detail: providerLabel(profile.provider, text), headerAction: settings.id,
          composerAction: models.id, composerStatus: inputUsage(state, text)},
        text: current?.answer ?? text.emptyQuestion,
        items: current ? [{id: "question", text: current.question}] : [],
        actions: [settings, models],
        input: {id: "ask", label: text.writeQuestion, maxBytes: QUESTION_BYTES, https: modelRequest(profile, profile.model, "send")},
      } : {
        page, text: text.welcome, actions: connection ? [models, settings] : [settings],
      };
      if (state.turns.length) view.actions.push(history);
      if (current) view.actions.push(newQuestion);
      break;
    }
    case "history":
      view = {
        page: {type: "form", title: text.recentQuestions, backAction: back.id, headerAction: newQuestion.id},
        text: "",
        actions: [back, newQuestion, ...state.turns.map((turn, index) => ({
          id: recordActionId(index), label: questionLabel(turn.question, index, text),
        }))],
      };
      break;
    case "record": {
      const turn = state.turns[state.recordIndex!]!;
      view = {
        page: {type: "compose", title: text.questionRecord, detail: modelLabel(turn.model, text), backAction: history.id},
        text: turn.answer, items: [{id: "question", text: turn.question}], actions: [history],
      };
      break;
    }
    case "settings": {
      view = {
        page: {type: "form", title: text.modelSettings, backAction: back.id},
        text: text.chooseProvider, items: [],
        actions: [...providerIds.map(id => ({
          id, label: providerLabel(id, text),
          ...(id === "custom" ? {icon: "globe" as const} : {https: catalogRequest({provider: id})}),
        })), back],
      };
      if (profile) {
        view.items!.push({id: "active", text: text.activeModel.replace("{model}", () => modelLabel(profile, text))});
      }
      break;
    }
    case "endpoint":
      view = {
        page: {type: "form", title: text.customGateway, backAction: previous.id},
        text: text.gatewayAddress, actions: [previous],
        input: {id: "endpoint", label: text.httpsAddress, maxBytes: 240},
      };
      break;
    case "credential":
      view = {
        page: {type: "form", title: text.customGateway, backAction: previous.id},
        text: text.connectModel,
        items: [{id: "recipient", text: state.draftUrl!}],
        actions: [{
          id: "configure", label: text.setKey, icon: "key",
          https: catalogRequest({provider: "custom", url: state.draftUrl!}),
        }, previous],
      };
      break;
    case "models": {
      const search = state.modelSearch;
      const results = modelResults(state);
      const options = results.visible.map(([index, id]) => ({
        id: modelActionId(index), label: id, https: modelRequest(connection!, id, "select"),
      }));
      if (search) {
        const closeSearch = {id: "back-to-models", label: text.backToModels};
        view = {
          page: {type: "form", title: text.searchModels, backAction: closeSearch.id,
            ...(search.query ? {detail: text.modelSearchQuery.replace("{query}", search.query)} : {})},
          text: search.query && !options.length ? text.noMatchingModels : "",
          actions: [closeSearch, ...options],
          input: {id: "model-query", label: text.modelName, maxBytes: MODEL_QUERY_BYTES},
        };
      } else {
        const chooseProvider = {id: "settings", label: text.chooseProvider, icon: "tune" as const};
        const refresh: WidgetAction = {
          id: "refresh-models", label: text.refreshModels, icon: "refresh", https: catalogRequest(connection!, "read"),
        };
        const openSearch: WidgetAction = {id: "search-models", label: text.searchModels, icon: "search"};
        const selectedAction = options.find(option => option.label === model)?.id;
        view = {
          page: {type: model ? "menu" : "form", title: text.chooseModel, detail: providerLabel(connection!.provider, text),
            backAction: back.id, headerAction: chooseProvider.id, ...(selectedAction ? {selectedAction} : {})},
          text: state.catalog!.more ? text.partialCatalog : "",
          actions: [back, chooseProvider, openSearch, refresh, ...options],
        };
      }
      if (results.hasPrevious) view.actions.push({id: "previous-models", label: text.previousModels});
      if (results.hasNext) view.actions.push({id: "next-models", label: text.nextModels});
      break;
    }
  }
  if (notice) view.page!.notice = text[notice];
  return view;
}

function viewLocalization(base: WidgetView, translated: WidgetView): WidgetLocalization {
  const labels: Record<string, string> = {};
  const add = (key: string, original?: string | null, localized?: string | null) => {
    if (localized != null && localized !== original) labels[key] = localized;
  };
  add("page.title", base.page?.title, translated.page?.title);
  add("page.detail", base.page?.detail, translated.page?.detail);
  add("page.notice", base.page?.notice, translated.page?.notice);
  add("page.composer-status", base.page?.composerStatus?.label, translated.page?.composerStatus?.label);
  add("input", base.input?.label, translated.input?.label);
  translated.actions.forEach((action, index) => {
    add(`action.${action.id}`, base.actions[index]?.label, action.label);
  });
  translated.items?.forEach((item, index) => add(`item.${item.id}`, base.items?.[index]?.text, item.text));
  return {...(translated.text === base.text ? {} : {text: translated.text}), labels};
}

function snapshot(state: State, notice?: Notice): WidgetSnapshot {
  const view = renderView(state, languageMessages(EKDYS_LANGUAGES), notice);
  if (EKDYS_PREVIEW) {
    for (const action of view.actions) delete action.https;
    if (view.input) delete view.input.https;
  }
  view.localizations = languageAlternatives(EKDYS_LANGUAGES, messages =>
    viewLocalization(view, renderView(state, messages, notice)));
  return {widgetVersion: 1, state, view};
}

function modelCatalog(provider: Provider, result?: DeviceResult): Catalog | null {
  if (EKDYS_PREVIEW) return {models: ["preview-small", "preview-large"], more: false};
  return readCatalog(provider, result);
}

function modelReply(model: Model, question: string, result?: DeviceResult) {
  if (EKDYS_PREVIEW) return {answer: `${model.model} · ${question}`};
  const response = readResponse(result);
  return response && readReply(model.provider, response);
}

function failure(result?: DeviceResult, catalog = false): Notice {
  switch (result?.status) {
    case "cancelled": return "cancelled";
    case "denied": return "denied";
    case "unavailable": return "unavailable";
    case "unknown": return catalog ? "catalogUnavailable" : "unknown";
    case "timeout": return "timeout";
  }
  switch (result && "code" in result ? result.code : "") {
    case "https_credential_needed": return "keyNeeded";
    case "https_access_rejected": return "keyRejected";
    case "https_rate_limited": return "rateLimited";
    case "https_service_unavailable": return "providerUnavailable";
    case "https_request_rejected": return catalog ? "catalogUnavailable" : "requestRejected";
    case "https_tls_failed":
    case "https_certificate_mismatch": return "tlsFailed";
    case "https_connect_failed": return "connectFailed";
    case "https_response_private": return "privateReply";
    case "https_public_address_required": return "publicAddressRequired";
    case "https_dns_failed":
    case "https_dns_timeout": return "dnsFailed";
    case "https_deadline_exceeded": return "timeout";
    case "https_redirect_refused": return "redirectRefused";
    case "https_response_invalid":
    case "https_response_too_large":
    case "https_confirmation_invalid": return catalog ? "invalidCatalog" : "invalidReply";
    default: return "requestFailed";
  }
}

const handle: WidgetHandler = input => {
  const respond = (state: State, notice?: Notice) => ({capability: "host.echo" as const, payload: snapshot(state, notice)});
  const reject = () => ({capability: "host.echo" as const, payload: {actionRejected: true as const}});
  if (input.widgetVersion !== 1) throw new Error("invalid_widget_input");
  if (!EKDYS_PREVIEW && !input.granted.includes("client.https.request")) return respond({...initial, stage: "offline"});
  if (input.event === null) return respond((input.state as State | null) ?? initial);
  const old = input.state as State, event = input.event;
  if (!old) throw new Error("invalid_agent_event");
  const state = {...old};
  const id = event.action, value = event.value?.trim() ?? "", result = event.deviceResult;
  const recordIndex = state.stage === "history" ? state.turns.findIndex((_, index) => recordActionId(index) === id) : -1;
  const modelList = state.stage === "models" ? modelResults(state) : undefined;
  const search = state.modelSearch;
  const selectedModel = modelList?.visible.find(([index]) => modelActionId(index) === id)?.[1];
  const provider = state.stage === "settings" ? providerIds.find(provider => provider === id) : undefined;
  if (id === "history" && (state.stage === "workspace" || state.stage === "record") && state.turns.length) {
    state.stage = "history";
    delete state.recordIndex;
  } else if (id === "new-question" && (state.stage === "history" || (state.stage === "workspace" && state.showLatest))) {
    state.stage = "workspace";
    state.showLatest = false;
  } else if (recordIndex >= 0) {
    state.recordIndex = recordIndex;
    state.stage = "record";
  } else if (id === "settings" && (state.stage === "workspace" || (modelList && !search))) {
    state.stage = "settings";
  } else if (id === "models" && state.stage === "workspace" && state.catalog) {
    state.stage = "models";
    state.modelPage = catalogPage(state.model === null ? 0 : state.catalog.models.indexOf(state.model));
  } else if (id === "previous" && state.stage === "credential") {
    state.stage = "endpoint";
  } else if (id === "previous" && state.stage === "endpoint") {
    state.draftUrl = null;
    state.stage = "settings";
  } else if (id === "back" && !search && ["settings", "history", "models"].includes(state.stage)) {
    state.stage = "workspace";
  } else if (provider === "custom") {
    state.stage = "endpoint";
  } else if (state.stage === "endpoint" && id === "endpoint") {
    if (!validGateway(value)) return respond(state, "invalidGateway");
    state.draftUrl = value;
    state.stage = "credential";
  } else if (provider || (state.stage === "credential" && id === "configure" && state.draftUrl)) {
    if (!EKDYS_PREVIEW && result?.status !== "ok") return respond(state, failure(result, true));
    const connection: Connection = provider ? {provider} : {provider: "custom", url: state.draftUrl!};
    const catalog = modelCatalog(connection.provider, result);
    // The host commits the candidate key only after the widget accepts the action.
    if (!catalog) return reject();
    state.connection = connection;
    state.catalog = catalog;
    state.model = null;
    state.inputTokens = null;
    state.draftUrl = null;
    state.modelPage = 0;
    state.stage = "models";
  } else if (id === "search-models" && modelList && !search) {
    state.modelSearch = {query: "", page: 0};
  } else if (id === "model-query" && search) {
    if (value.length > MODEL_QUERY_BYTES || !/^[A-Za-z0-9._-]+$/u.test(value)) {
      return respond(state, "invalidModelQuery");
    }
    state.modelSearch = {query: value.toLowerCase(), page: 0};
  } else if (id === "back-to-models" && search) {
    delete state.modelSearch;
  } else if (id === "refresh-models" && modelList && !search && state.connection) {
    if (!EKDYS_PREVIEW && result?.status !== "ok") return respond(state, failure(result, true));
    const catalog = modelCatalog(state.connection.provider, result);
    if (!catalog) return respond(state, "invalidCatalog");
    const position = state.model === null ? 0 : catalog.models.indexOf(state.model);
    state.catalog = catalog;
    state.modelPage = catalogPage(position);
    return respond(state, position === -1 && !catalog.more ? "activeModelMissing" : "modelsRefreshed");
  } else if ((id === "previous-models" && modelList?.hasPrevious) ||
      (id === "next-models" && modelList?.hasNext)) {
    const step = id === "previous-models" ? -1 : 1;
    if (search) state.modelSearch = {...search, page: search.page + step};
    else state.modelPage += step;
  } else if (selectedModel) {
    if (!EKDYS_PREVIEW && result?.status !== "ok") return respond(state, failure(result));
    if (state.model !== selectedModel) {
      state.showLatest = false;
      state.inputTokens = null;
    }
    state.model = selectedModel;
    state.stage = "workspace";
    delete state.modelSearch;
  } else if (state.stage === "workspace" && state.connection && state.model && id === "ask") {
    if (!EKDYS_PREVIEW && result?.status !== "ok") return respond(state, failure(result));
    if (!value || !validUnicode(value) || utf8Bytes(value) > QUESTION_BYTES ||
        /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u.test(value)) return reject();
    const model = {provider: state.connection.provider, model: state.model};
    const reply = modelReply(model, value, result);
    if (!reply) return reject();
    if (typeof reply === "string") return respond(state, reply);
    const turn = {question: value, answer: reply.answer, model};
    state.turns = [turn, ...state.turns].slice(0, MAX_TURNS);
    state.showLatest = true;
    state.inputTokens = reply.inputTokens ?? null;
  } else {
    return reject();
  }
  return respond(state);
};
Object.assign(globalThis, {handle});
