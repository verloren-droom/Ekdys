import { i18n } from "./i18n/messages.js";
import { localizeWidget, type WidgetView, type JsonValue } from "@ekdys/plugin-sdk";
import { MAX_QUERY_BYTES, MESSAGE_PAGE_SIZE } from "../shared/limits.js";

export type SearchState = { query: string; before: number | null; matches: { sequence: number; text: string }[] };

export const startSearch = "search-history";
export const submitSearch = "search-text";
export const selectMatch = "search-match";
export const closeSearch = "close-search";

export function searchPage(query: string, response?: Record<string, JsonValue>): SearchState {
  if (!response) return { query, before: null, matches: [] };
  const { messages, nextBefore } = response;
  const sequence = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) > 0;
  if (!Array.isArray(messages) || messages.length > MESSAGE_PAGE_SIZE || !(nextBefore === null || sequence(nextBefore))) {
    throw new Error("invalid_chat_search");
  }
  const matches = messages.map(message => {
    if (!message || typeof message !== "object" || Array.isArray(message) ||
        !sequence(message.sequence) || typeof message.text !== "string" || !message.text.trim()) {
      throw new Error("invalid_chat_search");
    }
    return { sequence: message.sequence, text: message.text };
  }).reverse();
  return { query, before: nextBefore, matches };
}

function preview(text: string): string {
  let prefix = "";
  let length = 0;
  for (const character of text.trim()) {
    prefix += character;
    if (++length === 30) break;
  }
  return prefix;
}

export function searchView(page: SearchState): WidgetView {
  const rows: { id: string; label: string; detail?: string }[] = page.matches.map(match => ({
    id: "m" + match.sequence, label: "#" + match.sequence,
    detail: preview(match.text),
  }));
  return localizeWidget(i18n, text => {
    if (page.before !== null) rows.push(text.entry("more", "moreMatches"));
    return {
      text: "",
      trayLabel: text("trayLabel", "searchHistory"),
      actions: [text.action(closeSearch, "searchHistory")],
      dialog: {
        title: text("dialog.title", "searchHistory"), closeAction: closeSearch,
        submitLabel: text("dialog.submit", "searchHistory"), blocked: false,
      },
      input: { id: submitSearch, label: text("input", "searchHint"), maxBytes: MAX_QUERY_BYTES },
      navigation: {
        id: selectMatch, label: text("navigationLabel", "searchResults"),
        emptyText: text("navigationEmptyText", page.query ? "noMatches" : "searchHint"),
        items: rows, selected: null,
      },
    };
  });
}
