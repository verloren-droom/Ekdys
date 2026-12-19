import {
  displayTitle, localizeWidget, utf8Bytes, validUnicode,
  type DeviceResult, type WidgetAction, type WidgetHandler,
  type MessageKey, type WidgetMessage, type WidgetSnapshot, type WidgetText, type WidgetView,
} from "@ekdys/plugin-sdk";
import {
  providerIds, providerName, validGateway,
  type catalogRequest, type modelRequest, type readCatalog, type readReply,
  type Catalog, type Connection, type Model, type Provider,
} from "./providers.js";
import { i18n, type Messages } from "./i18n/messages.js";

type Requests = {catalog: typeof catalogRequest; model: typeof modelRequest};
type ModelSource = {
  requests?: Requests;
  catalog: typeof readCatalog;
  reply(model: Model, question: string, result?: DeviceResult): ReturnType<typeof readReply> | null;
};
type Notice = MessageKey<Messages>;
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

function inputUsage(state: State, text: WidgetText<Messages>) {
  const usage = (message: WidgetMessage<Messages>) => text("page.composer-status", message);
  const {inputTokens, model, catalog} = state;
  if (inputTokens === null) return {label: usage("usageUnavailable")};
  const limit = model && catalog?.limits && Object.hasOwn(catalog.limits, model)
    ? catalog.limits[model] : undefined;
  if (!limit) return {label: usage(m => m.usageCount({ tokens: inputTokens }))};
  const percentage = Math.round(inputTokens / limit * 100);
  return {
    label: usage(m => m.usageRatio({ tokens: inputTokens, limit, percent: percentage })),
    progress: Math.min(10_000, Math.round(inputTokens / limit * 10_000)),
  };
}

function modelResults(state: State) {
  const search = state.modelSearch;
  const page = search?.page ?? state.modelPage;
  const offset = page * MODELS_PER_PAGE;
  const end = offset + MODELS_PER_PAGE;
  const visible: [number, string][] = [];
  const models = state.catalog!.models;
  const hasPrevious = page > 0;
  if (!search) {
    for (let i = offset; i < end && i < models.length; i++) visible.push([i, models[i]!]);
    return {visible, hasPrevious, hasNext: end < models.length};
  }
  if (!search.query) return {visible, hasPrevious, hasNext: false};
  let matches = 0;
  for (const [index, model] of models.entries()) {
    if (!model.toLowerCase().includes(search.query)) continue;
    if (matches === end) return {visible, hasPrevious, hasNext: true};
    if (matches++ >= offset) visible.push([index, model]);
  }
  return {visible, hasPrevious, hasNext: false};
}

function catalogPage(modelIndex: number): number {
  return Math.floor(Math.max(0, modelIndex) / MODELS_PER_PAGE);
}

function questionLabel(question: string, index: number, text: WidgetText<Messages>): string {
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
  return displayTitle(preview) ? preview :
    text(`action.${recordActionId(index)}`, m => m.questionNumber({ number: index + 1 }));
}

function renderView(state: State, text: WidgetText<Messages>, notice?: Notice, requests?: Requests): WidgetView {
  const { action } = text;
  const title = (message: Notice) => text("page.title", message);
  const body = (message: Notice) => text("text", message);
  if (state.stage === "offline") return {page: {type: "compose", title: title("title")}, text: body("denied"), actions: []};
  const {stage, connection, model} = state;
  const profile = connection && model ? {...connection, model} : null;
  const back = () => action("back", "backToWorkspace");
  const previous = () => action("previous", "previous");
  const history = () => action("history", "recentQuestions", "history");
  const newQuestion = () => action("new-question", "newQuestion", "add");
  let view: WidgetView;
  switch (stage) {
    case "workspace": {
      const page = {type: "compose" as const, title: title("title")};
      const settings = action("settings", profile ? "modelSettings" : "chooseProvider", "tune");
      const models = () => model ? {id: "models", label: model} : action("models", "chooseModel");
      const current = state.showLatest ? state.turns[0] : undefined;
      view = profile ? {
        page: {...page, detail: text("page.detail", m => providerLabel(profile.provider, m)), headerAction: settings.id,
          composerAction: "models", composerStatus: inputUsage(state, text)},
        text: current?.answer ?? body("emptyQuestion"),
        items: current ? [{id: "question", text: current.question}] : [],
        actions: [settings, models()],
        input: {id: "ask", label: text("input", "writeQuestion"), maxBytes: QUESTION_BYTES,
          ...(requests && {https: requests.model(profile, profile.model, "send")})},
      } : {
        page, text: body("welcome"), actions: connection ? [models(), settings] : [settings],
      };
      if (state.turns.length) view.actions.push(history());
      if (current) view.actions.push(newQuestion());
      break;
    }
    case "history":
      view = {
        page: {type: "form", title: title("recentQuestions"), backAction: "back", headerAction: "new-question"},
        text: "",
        actions: [back(), newQuestion(), ...state.turns.map((turn, index) => ({
          id: recordActionId(index), label: questionLabel(turn.question, index, text),
        }))],
      };
      break;
    case "record": {
      const turn = state.turns[state.recordIndex!]!;
      view = {
        page: {type: "compose", title: title("questionRecord"), detail: text("page.detail", m => modelLabel(turn.model, m)), backAction: "history"},
        text: turn.answer, items: [{id: "question", text: turn.question}], actions: [history()],
      };
      break;
    }
    case "settings": {
      view = {
        page: {type: "form", title: title("modelSettings"), backAction: "back"},
        text: body("chooseProvider"), items: [],
        actions: [...providerIds.map(id => ({
          id, label: text(`action.${id}`, m => providerLabel(id, m)),
          ...(id === "custom" ? {icon: "globe" as const} : requests && {https: requests.catalog({provider: id})}),
        })), back()],
      };
      if (profile) {
        view.items!.push({id: "active", text: text("item.active", m => m.activeModel({ model: modelLabel(profile, m) }))});
      }
      break;
    }
    case "endpoint":
      view = {
        page: {type: "form", title: title("customGateway"), backAction: "previous"},
        text: body("gatewayAddress"), actions: [previous()],
        input: {id: "endpoint", label: text("input", "httpsAddress"), maxBytes: 240},
      };
      break;
    case "credential":
      view = {
        page: {type: "form", title: title("customGateway"), backAction: "previous"},
        text: body("connectModel"),
        items: [{id: "recipient", text: state.draftUrl!}],
        actions: [{
          ...action("configure", "setKey", "key"),
          ...(requests && {https: requests.catalog({provider: "custom", url: state.draftUrl!})}),
        }, previous()],
      };
      break;
    case "models": {
      const search = state.modelSearch;
      const results = modelResults(state);
      const options = results.visible.map(([index, id]) => ({
        id: modelActionId(index), label: id, ...(requests && {https: requests.model(connection!, id, "select")}),
      }));
      if (search) {
        const closeSearch = action("back-to-models", "backToModels");
        view = {
          page: {type: "form", title: title("searchModels"), backAction: closeSearch.id,
            ...(search.query ? {detail: text("page.detail", m => m.modelSearchQuery({ query: search.query }))} : {})},
          text: search.query && !options.length ? body("noMatchingModels") : "",
          actions: [closeSearch, ...options],
          input: {id: "model-query", label: text("input", "modelName"), maxBytes: MODEL_QUERY_BYTES},
        };
      } else {
        const chooseProvider = action("settings", "chooseProvider", "tune");
        const refresh: WidgetAction = {
          ...action("refresh-models", "refreshModels", "refresh"),
          ...(requests && {https: requests.catalog(connection!, "read")}),
        };
        const openSearch: WidgetAction = action("search-models", "searchModels", "search");
        const selectedAction = options.find(option => option.label === model)?.id;
        view = {
          page: {type: model ? "menu" : "form", title: title("chooseModel"), detail: text("page.detail", m => providerLabel(connection!.provider, m)),
            backAction: "back", headerAction: chooseProvider.id, ...(selectedAction ? {selectedAction} : {})},
          text: state.catalog!.more ? body("partialCatalog") : "",
          actions: [back(), chooseProvider, openSearch, refresh, ...options],
        };
      }
      if (results.hasPrevious) view.actions.push(action("previous-models", "previousModels"));
      if (results.hasNext) view.actions.push(action("next-models", "nextModels"));
      break;
    }
  }
  if (notice) view.page!.notice = text("page.notice", notice);
  return view;
}

function snapshot(state: State, requests?: Requests, notice?: Notice): WidgetSnapshot {
  const view = localizeWidget(i18n, text => renderView(state, text, notice, requests));
  return {widgetVersion: 1, state, view};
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

export function workspace(source: ModelSource | null): WidgetHandler {
  return input => {
    const respond = (state: State, notice?: Notice) => ({capability: "host.echo" as const, payload: snapshot(state, source?.requests, notice)});
    const reject = () => ({capability: "host.echo" as const, payload: {actionRejected: true as const}});
    if (input.widgetVersion !== 1) throw new Error("invalid_widget_input");
    if (!source) return respond({...initial, stage: "offline"});
    const old = input.state as State | null;
    const event = input.event;
    if (!event) return respond(old && old.stage !== "offline" ? old : initial);
    if (!old) throw new Error("invalid_agent_event");
    const state = {...old};
    const id = event.action, value = event.value?.trim() ?? "", result = event.deviceResult;
    const requestFailed = source.requests && result?.status !== "ok";
    const recordIndex = state.stage === "history" ? state.turns.findIndex((_, index) => recordActionId(index) === id) : -1;
    const choosingModel = state.stage === "models";
    const modelList = choosingModel && (id.startsWith("select-model-") || id === "next-models" || id === "previous-models")
      ? modelResults(state) : undefined;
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
    } else if (id === "settings" && (state.stage === "workspace" || (choosingModel && !search))) {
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
      if (requestFailed) return respond(state, failure(result, true));
      const connection: Connection = provider ? {provider} : {provider: "custom", url: state.draftUrl!};
      const catalog = source.catalog(connection.provider, result);
      // The host commits the candidate key only after the widget accepts the action.
      if (!catalog) return reject();
      state.connection = connection;
      state.catalog = catalog;
      state.model = null;
      state.inputTokens = null;
      state.draftUrl = null;
      state.modelPage = 0;
      state.stage = "models";
    } else if (id === "search-models" && choosingModel && !search) {
      state.modelSearch = {query: "", page: 0};
    } else if (id === "model-query" && search) {
      if (value.length > MODEL_QUERY_BYTES || !/^[A-Za-z0-9._-]+$/u.test(value)) {
        return respond(state, "invalidModelQuery");
      }
      state.modelSearch = {query: value.toLowerCase(), page: 0};
    } else if (id === "back-to-models" && search) {
      delete state.modelSearch;
    } else if (id === "refresh-models" && choosingModel && !search && state.connection) {
      if (requestFailed) return respond(state, failure(result, true));
      const catalog = source.catalog(state.connection.provider, result);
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
      if (requestFailed) return respond(state, failure(result));
      if (state.model !== selectedModel) {
        state.showLatest = false;
        state.inputTokens = null;
      }
      state.model = selectedModel;
      state.stage = "workspace";
      delete state.modelSearch;
    } else if (state.stage === "workspace" && state.connection && state.model && id === "ask") {
      if (requestFailed) return respond(state, failure(result));
      if (!value || !validUnicode(value) || utf8Bytes(value) > QUESTION_BYTES ||
          /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u.test(value)) return reject();
      const model = {provider: state.connection.provider, model: state.model};
      const reply = source.reply(model, value, result);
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
}
