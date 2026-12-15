import type { WidgetHandler, WidgetInput } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { MESSAGE_PAGE_SIZE } from "../shared/limits.js";
import { normalizeForMatch, searchQuery } from "../shared/text.js";
import {
  appendSent, conversationAction, conversationView, optionsAction, optionsView, preferenceChange,
  send, sequenceOf, withdraw, type ConnectionMessages, type State,
} from "./connected.js";
import { returnToChat } from "./group-details.js";
import {
  closeSearch, searchPage, searchView, selectMatch, startSearch, submitSearch, type SearchState,
} from "./history-search.js";

declare const EKDYS_LANGUAGES: { fallback: string; catalogs: Record<string, ConnectionMessages> };
const { fallback, catalogs } = EKDYS_LANGUAGES;

function conversation(state: State) {
  return conversationView(state, fallback, catalogs, { local: true });
}

function previewSearch(messages: State["messages"], query: string, before: number | null) {
  const normalized = searchQuery(query);
  if (!normalized) return undefined;
  const matches: SearchState["matches"] = [];
  for (let i = messages.length - 1; i >= 0; i--) {
    const item = messages[i]!;
    const sequence = sequenceOf(item);
    if ((before !== null && sequence >= before) || !item.text ||
        !normalizeForMatch(item.text).includes(normalized)) continue;
    if (matches.length === MESSAGE_PAGE_SIZE) return { query, matches, before: matches.at(-1)!.sequence };
    matches.push({ sequence, text: item.text });
  }
  return { query, matches, before: null };
}

function conversationPreview(input: WidgetInput) {
  const caller = "a".repeat(32);
  const peer = "b".repeat(32);
  const key = "peer:" + peer;
  const previous = input.state as State | null;
  const state: State = previous?.selected ? previous : {
    incoming: 0, nextAfter: null, nextBefore: null, nextNewer: null, selected: key,
    entries: [{key, name: "Alex", muted: false, pinned: false}],
    messages: [{id: "m1", side: "incoming", sender: "Alex", senderId: "user:" + peer, text: "Hello!"}],
    readThrough: 1,
  };
  const entry = state.entries[0]!;
  const event = input.event;
  const rejected = { actionRejected: true as const };
  if (!event) {
    if (state.search) return { widgetVersion: 1 as const, state, view: searchView(state.search, fallback, catalogs) };
    return state.options ? optionsView(state, entry, fallback, catalogs) : conversation(state);
  }
  if (state.search || event.action === startSearch) {
    const { options, search, ...next } = state;
    if (event.action === closeSearch || event.action === selectMatch &&
        search?.matches.some(match => "m" + match.sequence === event.value)) {
      return conversation(next);
    }
    let page: SearchState | undefined;
    if (options && event.action === startSearch) page = searchPage("");
    if (search && event.action === submitSearch && event.value) page = previewSearch(state.messages, event.value, null);
    if (search?.before && event.action === selectMatch && event.value === "more") {
      page = previewSearch(state.messages, search.query, search.before);
    }
    if (!page) return rejected;
    return { widgetVersion: 1 as const, state: { ...next, search: page }, view: searchView(page, fallback, catalogs) };
  }
  if (event.action === send && event.value?.trim()) {
    const sequence = sequenceOf(state.messages.at(-1)!) + 1;
    const sent = appendSent(state, {sequence}, event, caller);
    return conversation({...sent, nextBefore: null});
  }
  const change = preferenceChange(event.action, event.value);
  if (change) {
    const updated = {...entry, ...change};
    return optionsView({...state, entries: [updated]}, updated, fallback, catalogs);
  }
  if (event.action === optionsAction) return optionsView({...state, options: "menu"}, entry, fallback, catalogs);
  if (event.action === returnToChat || event.action === conversationAction) {
    const {options: _options, ...next} = state;
    return conversation(next);
  }
  if (event.action === "retract" && event.value &&
      state.messages.some(item => item.id === event.value && item.side === "outgoing" && item.text != null)) {
    return conversation(withdraw(state, event.value));
  }
  return rejected;
}

const handle: WidgetHandler = input => ({ capability: "host.echo", payload: conversationPreview(input) });
Object.assign(globalThis, { handle });
