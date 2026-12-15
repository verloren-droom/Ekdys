import type { WidgetView, WidgetLocalization, WidgetListItem, JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { languageAlternatives } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { MAX_QUERY_BYTES, MESSAGE_PAGE_SIZE } from "../shared/limits.js";
import { normalizeForMatch, searchQuery } from "../shared/text.js";

export type SearchMessages = Record<"searchHistory" | "searchHint" | "searchResults" | "noMatches" | "moreMatches", string>;
export type SearchState = { query: string; before: number | null; matches: { sequence: number; text: string }[] };

export const startSearch = "search-history";
export const submitSearch = "search-text";
export const selectMatch = "search-match";
export const closeSearch = "close-search";

export function previewSearch(messages: WidgetListItem[], query: string, before: number | null) {
  const normalized = searchQuery(query);
  if (!normalized) return undefined;
  const matches: SearchState["matches"] = [];
  for (let i = messages.length - 1; i >= 0; i--) {
    const item = messages[i]!;
    const sequence = Number(item.id.slice(1));
    if ((before !== null && sequence >= before) || !item.text ||
        !normalizeForMatch(item.text).includes(normalized)) continue;
    if (matches.length === MESSAGE_PAGE_SIZE) return { query, matches, before: matches.at(-1)!.sequence };
    matches.push({ sequence, text: item.text });
  }
  return { query, matches, before: null };
}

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

export function searchView(page: SearchState, fallback: string, catalogs: Record<string, SearchMessages>): WidgetView {
  const rows: { id: string; label: string; detail?: string }[] = page.matches.map(match => ({
    id: "m" + match.sequence, label: "#" + match.sequence,
    detail: Array.from(match.text.trim()).slice(0, 30).join(""),
  }));
  const labels = (language: SearchMessages) => ({
    text: "", trayLabel: language.searchHistory, navigationLabel: language.searchResults,
    navigationEmptyText: page.query ? language.noMatches : language.searchHint,
    labels: { "dialog.title": language.searchHistory, "dialog.submit": language.searchHistory,
      input: language.searchHint, "entry.more": language.moreMatches },
  }) satisfies WidgetLocalization;
  const messages = catalogs[fallback]!;
  const base = labels(messages);
  if (page.before !== null) rows.push({ id: "more", label: messages.moreMatches });
  return {
    text: "", actions: [{ id: closeSearch, label: messages.searchHistory }],
    dialog: { title: messages.searchHistory, closeAction: closeSearch, submitLabel: messages.searchHistory, blocked: false },
    input: { id: submitSearch, label: messages.searchHint, maxBytes: MAX_QUERY_BYTES },
    navigation: { id: selectMatch, label: base.navigationLabel, emptyText: base.navigationEmptyText,
      items: rows, selected: null },
    localizations: languageAlternatives({ fallback, catalogs }, labels),
  };
}
