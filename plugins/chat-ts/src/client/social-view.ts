import {
  localizeWidget, type MessageKey, type WidgetInput, type WidgetNavigation,
  type WidgetSnapshot, type WidgetText, type WidgetView,
} from "@ekdys/plugin-sdk";
import { MAX_GROUP_NAME_BYTES } from "../shared/limits.js";
import { accountName } from "./account-name.js";
import {
  type Contact, type ContactAction, type Form, type GroupForm, type Requests, type SearchForm, friendId,
  acceptContact, availableContactActions, categoryId, closeId, contactActions, createGroup, declineContact,
  moreContacts, moreFriends, moreRequests, receivedRequests, sentRequests, syncRequests, withdrawFriend,
} from "./contacts.js";
import { i18n, type Messages } from "./i18n/messages.js";

type Text = WidgetText<Messages>;

export function offline(input: WidgetInput): WidgetSnapshot {
  if (input.event !== null) throw new Error("chat_login_required");
  const view = localizeWidget(i18n, text => ({
    text: text("text", "unavailable"), trayLabel: text("trayLabel", "title"),
    layout: "conversation", actions: [],
    navigation: {
      id: "conversation", label: text("navigationLabel", "navigationLabel"),
      emptyText: text("navigationEmptyText", "navigationEmptyText"),
      selected: null, items: [], toolbarActions: [], recentFirst: true,
    },
  }));
  return { widgetVersion: 1, state: null, view };
}

function groupForm(form: GroupForm, text: Text): WidgetView {
  const items = form.friends.map(({ name }, index) => ({ id: friendId(index), label: name }));
  const actions = [text.action(closeId, "close")];
  if (form.next) actions.push(text.action(moreFriends, "moreFriends", "more"));
  return {
    text: "", trayLabel: text("trayLabel", "title"),
    actions,
    dialog: {
      title: text("dialog.title", "createGroup"), closeAction: closeId,
      submitLabel: text("dialog.submit", "createGroup"), blocked: false,
      picker: {
        filterLabel: text("dialog.filter", "filterFriends"),
        selectionLabel: text("dialog.selection", "selectedMembers"),
        selected: form.selected.map(friendId),
      },
    },
    input: { id: "group-name", label: text("input", "groupName"), maxBytes: MAX_GROUP_NAME_BYTES },
    navigation: {
      id: "select-member", label: text("navigationLabel", "friends"),
      emptyText: text("navigationEmptyText", "noFriends"), selected: null, items,
    },
  };
}

function resultStatus(contact: Contact): MessageKey<Messages> | undefined {
  if (contact.friendNotice) return contact.friendNotice;
  if (contact.withdrawalRejected) return "groupWithdrawalRejected";
  if (contact.status === "requested") return "pendingGroupRequest";
  if (contact.target.startsWith("group:")) return "resultGroup";
  if (contact.status === "friend") return "resultFriend";
  if (contact.status === "incoming" || contact.status === "outgoing") return "resultPending";
}

function searchForm(form: SearchForm, text: Text): WidgetView {
  const { category, search } = form;
  const actions = [text.action(closeId, "close")];
  if (search?.next) actions.push(text.action(moreContacts, "moreContacts"));
  const navigation: WidgetNavigation = {
    id: categoryId, selected: category, label: text("navigationLabel", "categories"),
    emptyText: text("navigationEmptyText", "noResults"),
    items: [text.entry("users", "users"), text.entry("groups", "groups")],
  };
  if (search?.results.length) {
    const targets = new Map<ContactAction, string[]>();
    for (const [index, contact] of search.results.entries()) {
      const id = "result-" + index;
      const status = resultStatus(contact);
      navigation.items.push({
        id, label: contact.name || contact.target.slice(contact.target.indexOf(":") + 1),
        ...(status ? { detail: text(`entry.${id}.detail`, status) } : {}),
        ...(contact.target.startsWith("user:") ? { accountId: contact.target } : { group: true }),
      });
      for (const action of availableContactActions(contact)) {
        const rows = targets.get(action);
        if (rows) rows.push(id);
        else targets.set(action, [id]);
      }
    }
    if (targets.size) navigation.entryActions = Array.from(targets, ([id, items]) => ({
      ...text.action(id, contactActions[id]), items,
    }));
  }
  return {
    text: search && !search.results.length && !search.next ? text("text", "noResults") : "",
    trayLabel: text("trayLabel", "title"), actions, navigation,
    dialog: {
      title: text("dialog.title", "addContacts"), closeAction: closeId,
      submitLabel: text("dialog.submit", "search"), blocked: false,
    },
    input: { id: "contact-query", label: text("input", category === "users" ? "findUser" : "findGroup"), maxBytes: 128 },
  };
}

export function formView(state: Form): WidgetSnapshot {
  const view = localizeWidget(i18n, text =>
    state.page === createGroup ? groupForm(state, text) : searchForm(state, text));
  return { widgetVersion: 1, state, view };
}

function contactView(contact: Contact, text: Text): WidgetView {
  const notice = contact.friendNotice ?? (contact.withdrawalRejected ? "groupWithdrawalRejected" :
    contact.status === "requested" ? "pendingGroupRequest" :
    contact.status === "cancelled" ? "groupRequestWithdrawn" :
    contact.status === "outgoing" ? "pending" :
    ["friend", "saved", "declined"].includes(contact.status) ? "done" : undefined);
  const target = contact.target.startsWith("group:")
    ? [contact.name, contact.target].filter(Boolean).join(" · ") : contact.name || accountName(undefined, contact.target);
  return {
    text: notice ? text("text", notice) : "", trayLabel: text("trayLabel", "title"),
    actions: [text.action(closeId, "close"), ...availableContactActions(contact).map(id => text.action(id, contactActions[id]))],
    dialog: { title: text("dialog.title", "addContacts"), closeAction: closeId },
    items: [{ id: "target", text: target }],
  };
}

function requestView(state: Requests, text: Text): WidgetView {
  const inbox = state.direction === "incoming";
  const actions = [
    text.action(closeId, "close"), text.action(receivedRequests, "receivedFriendRequests"),
    text.action(sentRequests, "sentFriendRequests"),
  ];
  if (state.next) actions.push(text.action(moreRequests, "more"));
  const navigation: WidgetNavigation = {
    id: "friend-request-entry", selected: null,
    label: text("navigationLabel", inbox ? "receivedFriendRequests" : "sentFriendRequests"),
    emptyText: text("navigationEmptyText", inbox ? "noReceivedFriendRequests" : "noSentFriendRequests"),
    items: state.entries.map((entry, i) => ({ id: "r" + i, label: entry.name, accountId: entry.peer })),
  };
  if (navigation.items.length) {
    const items = navigation.items.map(row => row.id);
    const choices = inbox ? [text.action(acceptContact, "acceptFriendRequest"), text.action(declineContact, "decline")] :
      [text.action(withdrawFriend, "withdrawFriendRequest")];
    navigation.entryActions = choices.map(choice => ({ ...choice, items }));
  }
  return {
    text: state.notice ? text("text", state.notice) : "",
    trayLabel: text("trayLabel", "title"), actions, syncAction: syncRequests, navigation,
    dialog: {
      title: text("dialog.title", "requests"), closeAction: closeId,
      tabs: { actions: [receivedRequests, sentRequests], selected: inbox ? receivedRequests : sentRequests },
    },
  };
}

export function resultView(state: Requests | Contact): WidgetSnapshot {
  const view = localizeWidget(i18n, text =>
    state.kind === "requests" ? requestView(state, text) : contactView(state, text));
  return { widgetVersion: 1, state, view };
}
