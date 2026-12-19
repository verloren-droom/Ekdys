import { localizeWidget, MAX_WIDGET_ITEMS, MAX_WIDGET_LIST_VIEW_BYTES, utf8Bytes, type WidgetAction, type WidgetListItem, type WidgetNavigation,
  type WidgetSnapshot, type WidgetText } from "@ekdys/plugin-sdk";
import { MAX_ATTACHMENT_COUNT } from "../shared/attachments.js";
import { MAX_TEXT_BYTES } from "../shared/limits.js";
import { accountName } from "./account-name.js";
import { readAttachment, sendAttachment } from "./attachments.js";
import {
  type ChatItem, type Entry, type State, itemId, sequenceOf,
  confirmRemoval, conversationAction, latest, newer, nextPage, notifyMessages, older, optionsAction,
  removeFriendAction, send, syncConversation, toggleMute, togglePin,
} from "./conversation.js";
import { groupDetails, returnToChat } from "./group-details.js";
import { startSearch } from "./history-search.js";
import { i18n, type Messages } from "./i18n/messages.js";

type Text = WidgetText<Messages>;

export function optionsView(state: State, target: Entry, notice?: "conversationLimit"): WidgetSnapshot {
  const view = localizeWidget(i18n, text => {
    const actions: WidgetAction[] = [
      text.action(returnToChat, "backToConversation"),
    ];
    const removing = state.options === "removeFriend";
    if (removing) {
      actions.push({...text.action(confirmRemoval, "removeFriend"), destructive: true});
    } else {
      actions.push(text.action(startSearch, "searchHistory", "search"));
      if (target.key.startsWith("group:")) {
        actions.push(text.action(groupDetails, "groupDetails"));
      }
      if (target.friendship !== undefined) {
        actions.push({...text.action(removeFriendAction, "removeFriend"), destructive: true});
      }
    }
    const message = removing ? "confirmRemoveFriend" : notice;
    return {
      text: message ? text("text", message) : "",
      trayLabel: text("trayLabel", "title"),
      actions,
      settings: removing ? [] : [
        {id: togglePin, label: text(`setting.${togglePin}`, "pin"), enabled: target.pinned},
        {id: toggleMute, label: text(`setting.${toggleMute}`, "muteConversation"), enabled: target.muted},
      ],
      dialog: {title: text("dialog.title", "conversationOptions"), closeAction: returnToChat, menu: true},
    };
  });
  return {widgetVersion: 1, state, view};
}

function navigation(state: State, toolbarActions: string[], text: Text): WidgetNavigation {
  const pins: string[] = [];
  let selected: string | null = null;
  const items = state.entries.map(entry => {
    const id = itemId(entry.key);
    if (entry.key === state.selected) selected = id;
    if (entry.pinned) pins.push(id);
    const group = entry.key.startsWith("group:");
    const detail = entry.lastMessagePreview === null
      ? text(`entry.${id}.detail`, "withdrawnPreview") : entry.lastMessagePreview;
    return {
      id, label: entry.name ?? (group ? entry.key.slice(6) : accountName(undefined, entry.key.slice(5))),
      ...(group ? {group: true as const} : {accountId: "user:" + entry.key.slice(5)}),
      ...(detail ? {detail} : {}),
      ...(entry.lastMessageAt === undefined ? {} : {lastMessageAt: entry.lastMessageAt}),
      ...(entry.unreadCount === undefined ? {} : {unreadCount: entry.unreadCount}),
      ...(entry.muted ? {indicator: {icon: "bellOff" as const, label: text("indicator.belloff", "muteConversation")}} : {}),
    };
  });
  return {
    id: conversationAction, label: text("navigationLabel", "navigationLabel"),
    emptyText: text("navigationEmptyText", "emptyDirectory"),
    selected, recentFirst: true, toolbarActions,
    ...(selected === null ? {} : {headerActions: [optionsAction]}),
    ...(pins.length ? {pinned: pins} : {}),
    items,
  };
}

function messageView(message: ChatItem, readThrough: number, text: Text): WidgetListItem {
  const {attachmentSlot: _slot, senderDeleted, quoteAuthorDeleted, ...item} = message;
  if (item.side === undefined) return item;
  if (senderDeleted) item.sender = text(`item.${item.id}.sender`, "deletedAccount");
  if (item.text === null) return item;
  if (item.quote && quoteAuthorDeleted) {
    item.quote = {...item.quote, author: text(`item.${item.id}.quote-author`, "deletedAccount")};
  }
  const menuAction = item.side === "outgoing"
    ? text.action("retract", "retract")
    : sequenceOf(item) > readThrough ? text.action("mark-read", "markRead") : undefined;
  return {
    ...item, canQuote: true,
    ...(item.attachmentBytes === undefined ? {} : {text: item.attachmentName ?? i18n.base.imageMessage}),
    ...(menuAction ? {menuAction} : {}),
    ...(item.quote ? {quoteAction: "locate-quote"} : {}),
  };
}

type Presentation = {
  notice?: "retractExpired" | "requestFailed" | "sentOutsideHistory" | undefined;
  notify?: boolean;
  local?: boolean;
  keepStart?: boolean;
};

// Keep cursors on the first and last visible items, including when captions,
// quotes or escaped content leave space for fewer than the maximum row count.
export function conversationView(state: State, options: Presentation = {}): WidgetSnapshot {
  const { messages } = state;
  function render(count: number) {
    if (count === messages.length) return renderConversation(state, options);
    const visible = options.keepStart ? messages.slice(0, count) : messages.slice(-count);
    return renderConversation({
      ...state, messages: visible,
      nextBefore: options.keepStart || options.local ? state.nextBefore : sequenceOf(visible[0]!),
      nextNewer: options.keepStart ? sequenceOf(visible.at(-1)!) : state.nextNewer,
    }, options);
  }
  let count = Math.min(messages.length, MAX_WIDGET_ITEMS);
  let snapshot = render(count);
  if (!count) return snapshot;
  // The common case renders only once. Rebuild only when trimming, since
  // dropping a row can remove translations and add paging controls.
  while (true) {
    const encoded = JSON.stringify(snapshot.view);
    if (encoded.length * 3 <= MAX_WIDGET_LIST_VIEW_BYTES) return snapshot;
    let excess = utf8Bytes(encoded) - MAX_WIDGET_LIST_VIEW_BYTES;
    if (excess <= 0) return snapshot;
    while (excess > 0 && count > 1) {
      const items = snapshot.view.items!;
      const removed = items[options.keepStart ? count - 1 : items.length - count]!;
      excess -= utf8Bytes(JSON.stringify(removed)) + 1;
      count--;
    }
    if (count === 1 && snapshot.view.items!.length === 1) throw new Error("chat_view_too_large");
    snapshot = render(count);
  }
}

function renderConversation(state: State, {notice, notify, local = false}: Presentation): WidgetSnapshot {
  const message = notice ?? (state.selected === null ? "chooseConversation" :
    state.messages.length === 0 ? "emptyConversation" : undefined);
  const view = localizeWidget(i18n, text => {
    const actions: WidgetAction[] = [];
    if (notify) actions.push({
      ...text.action(notifyMessages, "newMessages"), device: "client.notification.show",
    });
    const toolbar: string[] = [];
    if (!local) {
      for (const [id, key, icon] of [
        ["create-group", "createGroup", "groupAdd"],
        ["add-contacts", "addContacts", "personAdd"],
        ["requests", "requests", "inbox"],
      ] as const) {
        actions.push(text.action(id, key, icon));
        toolbar.push(id);
      }
    }
    if (state.nextAfter !== null) {
      actions.push(text.action(nextPage, "nextDirectory", "more"));
      toolbar.push(nextPage);
    }
    if (state.nextBefore !== null) {
      actions.push(text.action(older, "olderMessages", "history"));
    }
    if (state.nextNewer !== null) {
      actions.push(text.action(newer, "newerMessages"),
        text.action(latest, "latestMessages", "latest"));
    }
    const directory = navigation(state, toolbar, text);
    if (directory.selected !== null) {
      actions.push(text.action(optionsAction, "conversationOptions", "more"));
    }
    return {
      text: message ? text("text", message) : "",
      trayLabel: text("trayLabel", "title"),
      layout: "conversation", actions, navigation: directory,
      ...(local ? {} : {syncAction: syncConversation, shortcutActions: ["create-group", "requests"]}),
      ...(notify ? {notificationAction: notifyMessages} : {}),
      ...(state.incoming > 0 ? {statusItems: [{
        id: "requests", label: text("status.requests", "requests"),
        icon: "inbox" as const, count: state.incoming, action: "requests",
      }]} : {}),
      items: state.messages.map(item => messageView(item, state.readThrough ?? 0, text)),
      ...(!local && state.selected !== null ? {attachments: {
        pageTransfer: true, send: sendAttachment, read: readAttachment,
        label: text("attachments.label", "sendAttachment"), maxBytes: state.attachmentLimit ?? null,
        maxCount: state.attachmentCount ?? MAX_ATTACHMENT_COUNT, formats: state.formats ?? [],
      }} : {}),
      ...(state.selected === null ? {} : {input: {
        id: send, label: text("input", "writeMessage"), maxBytes: MAX_TEXT_BYTES,
        ...(state.selected.startsWith("group:") && state.members?.length
          ? {suggestions: state.members.map(({id, name}) => ({label: name, value: "@" + id}))} : {}),
      }}),
    };
  });
  return {widgetVersion: 1, state, view};
}
