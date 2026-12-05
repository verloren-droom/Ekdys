import { languageAlternatives,type WidgetHandler, type WidgetInput, type WidgetLocalization, type WidgetSnapshot, type WidgetView, type JsonValue, parseJsonValue, utf8Bytes} from "../../../../sdk/ts/dist/ekdys-sdk.js";

import {connected, resumableConversation, type ConnectionMessages} from "./connected.js";
import {accountName} from "./account-name.js";
import {contactId} from "./contact-id.js";

export type Messages = ConnectionMessages&Record<
  |"title"|"navigationLabel"|"navigationEmptyText"|"createGroup"|"addContacts"|"close"|"unavailable"|
  "groupName"|"friends"|"noFriends"|"filterFriends"|"selectedMembers"|"requestFriend"|"requestJoin"|
  "accept"|"decline"|"saveGroup"|"pending"|"moreFriends"|"done"|"requests"|"more"|"findUser"|"findGroup"|
  "search"|"categories"|"users"|"groups"|"noResults"|"pendingGroupRequest"|"withdrawGroupRequest"|
  "groupRequestWithdrawn"|"groupWithdrawalRejected"|
  "receivedFriendRequests"|"sentFriendRequests"|"noReceivedFriendRequests"|"noSentFriendRequests"|
  "acceptFriendRequest"|"withdrawFriendRequest"|"friendRequestWithdrawn"|
  "friendRequestChanged"|"resultFriend"|"resultPending"|"resultGroup",
  string>;

const createGroup = "create-group";
const addContacts = "add-contacts";
const toolbarActions = [createGroup, addContacts];
const categoryId = "search-category";
const closeId = "close-dialog";
const withdrawJoin = "withdraw-group-request";
const syncRequests = "sync-friend-requests";
const receivedRequests = "received-friend-requests";
const sentRequests = "sent-friend-requests";
const moreRequests = "more-requests";
const withdrawFriend = "withdraw-friend-request";
const moreContacts = "more-contact-results";
const acceptContact = "accept-contact";
const declineContact = "decline-contact";
const contactActions = {
  "request-friend": "requestFriend", [withdrawFriend]: "withdrawFriendRequest",
  [acceptContact]: "accept", [declineContact]: "decline",
  "join-group": "requestJoin", [withdrawJoin]: "withdrawGroupRequest", "save-group": "saveGroup",
} as const;
type ContactAction = keyof typeof contactActions;
type ContactCategory = "users"|"groups";
type RequestDirection = "incoming" | "outgoing";

function contactLabel(text: Messages, category: ContactCategory) {
  return category === "users" ? text.findUser : text.findGroup;
}

function presentation(
  text: Messages,
  page: string|null,
  category: ContactCategory,
): Required<WidgetLocalization> {
  if (page === null) {
    return {
      text: text.unavailable,
      trayLabel: text.title,
      navigationLabel: text.navigationLabel,
      navigationEmptyText: text.navigationEmptyText,
      labels: {},
    };
  }
  const creating = page === createGroup;
  return {
    text: text.unavailable,
    trayLabel: text.title,
    navigationLabel: creating ? text.friends : text.categories,
    navigationEmptyText: creating ? text.noFriends : text.noResults,
    labels: creating ? {
      "dialog.title": text.createGroup,
      "dialog.submit": text.createGroup,
      "dialog.filter": text.filterFriends,
      "dialog.selection": text.selectedMembers,
      input: text.groupName,
    } :
                       {
                         "dialog.title": text.addContacts,
                         "dialog.submit": text.search,
                         "entry.users": text.users,
                         "entry.groups": text.groups,
                         input: contactLabel(text, category),
                       },
  };
}

type Form = {
  page: string; category: ContactCategory; friends: string[]; names?: Record<string, string>; selected: string[]; group: string;
  next: string | null; search?: {query: string; results: Contact[]; next: string | null}
};
type Contact = {
  kind: "contact"; target: string; status: string; invitation: number | null; name: string;
  withdrawalRejected?: true;
  friendNotice?: "friendRequestWithdrawn" | "friendRequestChanged";
};
type RequestNotice = NonNullable<Contact["friendNotice"]>;
type Requests = {
  kind: "requests"; direction: RequestDirection;
  entries: {peer: string; invitation: number; name: string}[]; next: string | null;
  notice?: RequestNotice;
};
type FormState = Form|Contact|Requests;
type Catalogs = Record<string, Messages>;

function formView(
  page: string|null, category: ContactCategory, fallback: string, catalogs: Catalogs, form?: Form) {
  const messages = catalogs[fallback]!;
  const labels = (messages: Messages) => {
    const localized = presentation(messages, page, category);
    if (form) {
      localized.text = form.search && form.search.results.length === 0 && !form.search.next
        ? messages.noResults : "";
      if (form.next) localized.labels["entry.more"] = messages.moreFriends;
      for (const [index, contact] of (form.search?.results ?? []).entries()) {
        const status = resultStatus(messages, contact);
        if (status) localized.labels[`entry.result-${index}.detail`] = status;
        for (const action of availableContactActions(contact)) {
          localized.labels[`action.${action}`] = messages[contactActions[action]];
        }
      }
      if (form.search?.next) localized.labels[`action.${moreContacts}`] = messages.more;
    }
    return localized;
  };
  const label = labels(messages);
  const common = {
    text: label.text,
    trayLabel: label.trayLabel,
    localizations: languageAlternatives({ fallback, catalogs }, labels),
  };
  const navigation = {label: label.navigationLabel, emptyText: label.navigationEmptyText};
  const creating = page === createGroup;
  const resultActions = new Map<ContactAction, string[]>();
  form?.search?.results.forEach((contact, index) => {
    for (const action of availableContactActions(contact)) {
      const ids = resultActions.get(action) ?? [];
      ids.push("result-" + index);
      resultActions.set(action, ids);
    }
  });
  const view: WidgetView = page === null ?
    {
      ...common,
      layout: "conversation",
      actions: [],
      navigation: {
        ...navigation,
        id: "conversation",
        selected: null,
        items: [],
        toolbarActions: [],
        recentFirst: true,
      },
    } :
    {
      ...common,
      actions: [{id: closeId, label: messages.close},
        ...(form?.search?.next ? [{id: moreContacts, label: messages.more}] : [])],
      dialog: {
        title: creating ? messages.createGroup : messages.addContacts,
        closeAction: closeId,
        submitLabel: creating ? messages.createGroup : messages.search,
        blocked: form === undefined,
        ...(creating && {
          picker: {
            filterLabel: messages.filterFriends,
            selectionLabel: messages.selectedMembers,
          }
        }),
      },
      input: creating ? {id: "group-name", label: messages.groupName, maxBytes: 80} :
                        {id: "contact-query", label: contactLabel(messages, category), maxBytes: 128},
      ...(
        creating && form ? {items: form.selected.map((peer, i) => ({id: "s" + i, text: form.names?.[peer] ?? accountName(undefined, peer)}))} :
                           {}),
      navigation: creating ? {
        ...navigation,
        id: "select-member",
        selected: null,
        items: [
          ...(form?.friends ?? []).map((peer, index) => ({id: "f" + index, label: form?.names?.[peer] ?? accountName(undefined, peer)})),
          ...(form?.next ? [{id: "more", label: messages.moreFriends}] : [])
        ],
      } :
                             {
                               ...navigation,
                               id: categoryId,
                               selected: category,
                               items: [
                                 {id: "users", label: messages.users},
                                 {id: "groups", label: messages.groups},
                                 ...(form?.search?.results ?? []).map((contact, index) => {
                                   const detail = resultStatus(messages, contact);
                                   return {
                                     id: "result-" + index,
                                     label: contact.name || contact.target.slice(contact.target.indexOf(":") + 1),
                                     ...(detail ? {detail} : {}),
                                     ...(contact.target.startsWith("user:") ?
                                       {accountId: contact.target} : {group: true as const}),
                                   };
                                 }),
                               ],
                               ...(resultActions.size > 0 ? {entryActions: Array.from(resultActions, ([id, items]) => ({
                                 id, items, label: messages[contactActions[id]],
                               }))} : {}),
                             },
    };
  const state: JsonValue = form ?? page;
  return {widgetVersion: 1 as const, state, view};
}
export function offline(input: WidgetInput, fallback: string, catalogs: Catalogs) {
  if (input.event !== null) throw new Error("chat_login_required");
  return formView(null, "users", fallback, catalogs);
}

function object(value: JsonValue|undefined): Record<string, JsonValue> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("invalid_chat_result");
  return value;
}

function requestPage(
  data: Record<string, JsonValue>, direction: RequestDirection, after: string | null,
): Requests | null {
  if (!Array.isArray(data.entries) || data.entries.length > 12) return null;
  let previous = after;
  const entries: Requests["entries"] = [];
  for (const item of data.entries) {
    const { peer, invitation, status } = object(item);
    if (typeof peer !== "string" || !/^user:[0-9a-f]{32}$/u.test(peer) ||
        (previous !== null && peer <= previous) || status !== direction ||
        !validInvitation(invitation)) return null;
    entries.push({ peer, invitation, name: accountName(data, peer) });
    previous = peer;
  }
  const { nextAfter } = data;
  if (nextAfter !== null && (entries.length !== 12 || nextAfter !== previous)) return null;
  return { kind: "requests", direction, entries, next: nextAfter };
}

function resultStatus(messages: Messages, contact: Contact) {
  if (contact.friendNotice) return messages[contact.friendNotice];
  if (contact.withdrawalRejected) return messages.groupWithdrawalRejected;
  if (contact.status === "requested") return messages.pendingGroupRequest;
  if (contact.target.startsWith("group:")) return messages.resultGroup;
  if (contact.status === "friend") return messages.resultFriend;
  if (contact.status === "incoming" || contact.status === "outgoing") return messages.resultPending;
}

function availableContactActions(contact: Contact): ContactAction[] {
  if (contact.friendNotice) return [];
  switch (contact.status) {
    case "none": return ["request-friend"];
    case "outgoing": return [withdrawFriend];
    case "incoming":
    case "invited": return [acceptContact, declineContact];
    case "available": return ["join-group"];
    case "requested": return contact.withdrawalRejected ? [] : [withdrawJoin];
    case "member": return ["save-group"];
    default: return [];
  }
}

function searchContacts(
  form: Form, action: string, value: string | undefined, result: WidgetInput["accountResult"],
  self: string, fallback: string, catalogs: Catalogs,
) {
  const group = form.category === "groups";
  const kind = group ? "group" : "user";
  const more = action === moreContacts;
  const query = (more ? form.search?.query : value)?.trim().toLowerCase().replace(
    group ? /^group:/u : /^user:/u, "",
  ) ?? "";
  const after = more ? form.search?.next ?? null : null;
  const id = !more ? contactId(query, kind) : null;
  const target = id === null ? null : `${kind}:${id}`;
  const show = (results: Contact[], next: string | null = null) =>
    formView(form.page, form.category, fallback, catalogs, {...form, search: {query, results, next}});
  if (!query || target === self || (!group && !/^[a-f0-9]{1,32}$/u.test(query)) ||
      (more && after === null)) return show([]);
  if (!result) {
    const command = target
      ? group ? {operation: "group_lookup", group: id} : {operation: "friend_status", peer: target}
      : group ? {operation: "conversation_list", details: true, query, after}
      : {operation: "friend_list", query, after};
    return {accountRequest: JSON.stringify(command)};
  }
  if (target && group && result.status === "rejected") return show([]);
  if (result.status !== "read") return {actionRejected: true as const};
  const fetched = object(parseJsonValue(result.value));
  function candidate(raw: Record<string, JsonValue>, target: string): Contact {
    const status = raw.status ?? (group ? "member" : undefined);
    if (typeof status !== "string" ||
        !(group ? ["member", "invited", "available", "requested"] :
          ["none", "friend", "incoming", "outgoing"]).includes(status) ||
        (["incoming", "outgoing", "invited", "requested"].includes(status) && !validInvitation(raw.invitation))) {
      throw new Error("invalid_contact_search");
    }
    return {kind: "contact", target, status,
      invitation: validInvitation(raw.invitation) ? raw.invitation : null,
      name: group ? typeof raw.name === "string" ? raw.name : "" : accountName(fetched, target)};
  }
  if (target) {
    if (!group && fetched.status === "none" &&
        (fetched.accountNames === undefined || typeof object(fetched.accountNames)[target] !== "string")) return show([]);
    return show([candidate(fetched, target)]);
  }
  const {entries, nextAfter} = fetched;
  const required = group ? /^group:[a-f0-9]{32}$/u : /^user:[a-f0-9]{32}$/u;
  if (!Array.isArray(entries) || entries.length > 5 ||
      (nextAfter !== null && (typeof nextAfter !== "string" || !required.test(nextAfter) ||
        (after !== null && nextAfter <= after)))) return {actionRejected: true as const};
  let previous = after;
  const matches = entries.map(row => {
    const entry = object(row);
    const peer = group ? entry.key : entry.peer;
    if (typeof peer !== "string" || !required.test(peer) || peer === self ||
        (previous !== null && peer <= previous) || (nextAfter !== null && peer > nextAfter)) {
      throw new Error("invalid_contact_search");
    }
    previous = peer;
    return candidate(entry, peer);
  });
  return show(matches, nextAfter);
}

function resultView(state: Requests|Contact, fallback: string, catalogs: Catalogs): WidgetSnapshot {
  const actions: [string, keyof Messages][] = [[closeId, "close"]];
  if (state.kind === "requests") {
    actions.push([receivedRequests, "receivedFriendRequests"], [sentRequests, "sentFriendRequests"]);
    if (state.next) actions.push([moreRequests, "more"]);
  } else {
    for (const action of availableContactActions(state)) actions.push([action, contactActions[action]]);
  }
  const inbox = state.kind === "requests" && state.direction === "incoming";
  const requestActions: ContactAction[] = state.kind === "requests" && state.entries.length > 0
    ? inbox ? [acceptContact, declineContact] : [withdrawFriend]
    : [];
  const requestActionLabel = (m: Messages, id: ContactAction) =>
    id === acceptContact ? m.acceptFriendRequest : m[contactActions[id]];
  const title = (messages: Messages) =>
    state.kind === "requests" ? messages.requests : messages.addContacts;
  const label = (m: Messages) => ({
    text: state.kind === "requests"                          ? state.notice ? m[state.notice] : "" :
      state.friendNotice                                     ? m[state.friendNotice] :
      state.withdrawalRejected                               ? m.groupWithdrawalRejected :
      state.status === "requested"                           ? m.pendingGroupRequest :
      state.status === "cancelled"                           ? m.groupRequestWithdrawn :
      state.status === "outgoing"                            ? m.pending :
      ["friend", "saved", "declined"].includes(state.status) ? m.done :
                                                               "",
    trayLabel: m.title,
    navigationLabel: state.kind === "requests"
      ? m[inbox ? "receivedFriendRequests" : "sentFriendRequests"]
      : m.requests,
    navigationEmptyText: state.kind === "requests"
      ? m[inbox ? "noReceivedFriendRequests" : "noSentFriendRequests"]
      : m.noResults,
    labels: { "dialog.title": title(m),
      ...Object.fromEntries(actions.map(([id, key]) => ["action." + id, m[key]])),
      ...Object.fromEntries(requestActions.map(id => ["action." + id, requestActionLabel(m, id)])) },
  });
  const messages = catalogs[fallback]!;
  const labels = label(messages);
  const view: WidgetView = {
    text: labels.text,
    trayLabel: labels.trayLabel,
    actions: actions.map(([id, key]) => ({id, label: messages[key]})),
    ...(state.kind === "requests" ? { syncAction: syncRequests } : {}),
    dialog: {
      title: title(messages),
      closeAction: closeId,
      ...(state.kind === "requests" ? {
        tabs: { actions: [receivedRequests, sentRequests], selected: inbox ? receivedRequests : sentRequests },
      } : {}),
    },
    localizations: languageAlternatives({ fallback, catalogs }, label),
    ...(
      state.kind === "requests" ?
        {
          navigation: {
            id: "friend-request-entry",
            label: labels.navigationLabel,
            emptyText: labels.navigationEmptyText,
            selected: null,
            items: state.entries.map((entry, i) => ({id: "r" + i, label: entry.name, accountId: entry.peer})),
            ...(requestActions.length ? {entryActions: requestActions.map(id => ({
              id, label: requestActionLabel(messages, id), items: state.entries.map((_, i) => "r" + i),
            }))} : {}),
          }
        } :
        {items: [{id: "target", text: state.target.startsWith("group:")
          ? [state.name, state.target].filter(Boolean).join(" · ")
          : state.name || accountName(undefined, state.target)}]}),
  };
  return {widgetVersion: 1, state, view};
}

export function social(input: WidgetInput, fallback: string, catalogs: Catalogs):
  ReturnType<WidgetHandler>["payload"]|undefined {
  const previous = input.state && typeof input.state === "object" &&
    !Array.isArray(input.state) && "dialogReturn" in input.state
    ? input.state.dialogReturn ?? null : resumableConversation(input.state);
  const result = socialAction(input, fallback, catalogs, previous);
  if (previous !== null && result && "view" in result && result.view.dialog &&
      result.state !== null && typeof result.state === "object" && !Array.isArray(result.state)) {
    const action = input.event?.action;
    const original = input.state as FormState | null;
    const incoming = original && "kind" in original
      ? original.kind === "contact" ? original.status === "incoming" : original.direction === "incoming"
      : input.event?.value?.startsWith("result-") &&
        original?.search?.results[Number(input.event.value.slice(7))]?.status === "incoming";
    const decided = input.accountResult?.status === "committed" &&
      (action === acceptContact || action === declineContact) &&
      incoming;
    const dialogReturn = decided && typeof previous === "object" && !Array.isArray(previous) &&
      typeof previous.incoming === "number"
      ? { ...previous, incoming: Math.max(0, previous.incoming - 1) } : previous;
    return { ...result, state: { ...result.state, dialogReturn } };
  }
  return result;
}

function socialAction(input: WidgetInput, fallback: string, catalogs: Catalogs, previous: JsonValue):
  ReturnType<WidgetHandler>["payload"]|undefined {
  const event = input.event;
  if (!event || !input.account) return;
  const action = event.action;
  const state = input.state as FormState | null;
  const form = state && "page" in state ? state : null;
  const contact = state && "kind" in state && state.kind === "contact" ? state : null;
  const requests = state && "kind" in state && state.kind === "requests" ? state : null;
  const reply = input.accountResult;
  const request = (value: JsonValue) => ({accountRequest: JSON.stringify(value)});
  const rejected = {actionRejected: true as const};
  if (form?.page === addContacts && (action === "contact-query" || action === moreContacts)) {
    return searchContacts(form, action, event.value, reply, input.account.id, fallback, catalogs);
  }
  if (form?.page === addContacts && form.search && Object.hasOwn(contactActions, action)) {
    const search = form.search;
    const index = search.results.findIndex((_, index) => "result-" + index === event.value);
    const selected = search.results[index];
    if (!selected || !availableContactActions(selected).includes(action as ContactAction)) return rejected;
    const changed = socialAction({...input, state: selected}, fallback, catalogs, previous);
    if (!changed || !("view" in changed)) return changed;
    const result = changed.state as Contact;
    const {friendNotice, ...contact} = result;
    const updated = result.status === "declined" && !result.target.startsWith("group:")
      ? {...contact, status: "none"} : result.status === "cancelled"
      ? {...contact, status: "available"} : friendNotice === "friendRequestWithdrawn" ? contact : result;
    return formView(form.page, form.category, fallback, catalogs, {...form,
      search: {...search, results: search.results.map((contact, i) => i === index ? updated : contact)}});
  }
  if (requests && Object.hasOwn(contactActions, action)) {
    const selected = requests.entries.find((_, i) => event.value === "r" + i);
    if (!selected) return rejected;
    const row: Contact = {kind: "contact", target: selected.peer, name: selected.name,
      status: requests.direction, invitation: selected.invitation};
    if (!availableContactActions(row).includes(action as ContactAction)) return rejected;
    const changed = socialAction({...input, state: row}, fallback, catalogs, previous);
    if (!changed || !("view" in changed)) return changed;
    const {friendNotice: notice} = changed.state as Contact;
    const {notice: _notice, ...list} = requests;
    const entries = notice === "friendRequestChanged" ? list.entries : list.entries.filter(entry => entry !== selected);
    return resultView({...list, entries, ...(notice ? {notice} : {})}, fallback, catalogs);
  }
  if (action === closeId && (form || contact || requests)) {
    return connected({...input, state: previous, event: null}, fallback, catalogs);
  }
  if (!form && !contact && !requests && ![...toolbarActions, "requests"].includes(action)) return;
  const friendDecision = contact && !contact.target.startsWith("group:") &&
    (action === withdrawFriend || action === acceptContact || action === declineContact);
  if (friendDecision && reply?.status === "rejected") {
    return resultView({ ...contact, friendNotice: "friendRequestChanged" }, fallback, catalogs);
  }
  if (reply && !("value" in reply) &&
      !(reply.status === "rejected" && contact && action === withdrawJoin)) return rejected;
  const data = reply && "value" in reply ? object(parseJsonValue(reply.value)) : null;
  const direction = action === "requests" || requests && action === receivedRequests ? "incoming" :
    requests && action === sentRequests ? "outgoing" :
    requests && (action === moreRequests || action === syncRequests) ? requests.direction : undefined;
  if (direction) {
    const after = action === moreRequests ? requests?.next : null;
    if (action === moreRequests && !after) return rejected;
    if (!reply) return request({ operation: "friend_list", status: direction, after: after ?? null });
    if (reply.status !== "read" || !data) return rejected;
    const page = requestPage(data, direction, after ?? null);
    return page ? resultView(page, fallback, catalogs) : rejected;
  }
  if (toolbarActions.includes(action)) {
    if (action === createGroup && !data)
      return request({operation: "friend_list", status: "friend", after: null});
    const friends = action === createGroup && Array.isArray(data?.entries) ?
      data.entries.map(e => object(e).peer)
        .filter((p): p is string => typeof p === "string" && !!contactId(p, "user")) :
      [];
    return formView(action, "users", fallback, catalogs, {
      page: action,
      category: "users",
      friends,
      names: Object.fromEntries(friends.map(peer => [peer, accountName(data, peer)])),
      selected: [],
      group: input.account.requestId,
      next: typeof data?.nextAfter === "string" ? data.nextAfter : null
    });
  }
  if (form && action === categoryId && (event.value === "users" || event.value === "groups")) {
    const {search: _search, ...next} = form;
    return formView(form.page, event.value, fallback, catalogs, {...next, category: event.value});
  }
  if (form && action === "select-member") {
    if (event.value === "more" && form.next) {
      if (!data) return request({operation: "friend_list", status: "friend", after: form.next});
      if (!Array.isArray(data.entries)) return rejected;
      const friends = [...new Set([
        ...form.friends, ...data.entries.map(entry => {
          const peer = object(entry).peer;
          if (typeof peer !== "string" || !contactId(peer, "user"))
            throw new Error("invalid_friend_request");
          return peer;
        })
      ])];
      if (friends.length > 16) return rejected;
      return formView(
        form.page, form.category, fallback, catalogs,
        {...form, friends, names: {...form.names,
          ...Object.fromEntries(friends.filter(peer => form.names?.[peer] === undefined)
            .map(peer => [peer, accountName(data, peer)]))},
          next: typeof data.nextAfter === "string" ? data.nextAfter : null});
    }
    const peer = form.friends.find((_, i) => event.value === "f" + i);
    if (!peer) return rejected;
    const selected =
      form.selected.includes(peer) ? form.selected.filter(p => p !== peer) : [...form.selected, peer];
    if (selected.length > 8) return rejected;
    return formView(form.page, form.category, fallback, catalogs, {...form, selected});
  }
  let target = contact?.target ?? "";
  if (form && action === "group-name") {
    if (!event.value) return rejected;
    target = "group:" + form.group;
    if (!data) {
      const body = {
        operation: "group_create",
        group: form.group,
        name: event.value,
        ...(form.selected.length ? {invitees: form.selected} : {})
      };
      // IDs are ASCII. Name and JSON escaping have to fit the account's 512 byte limit.
      const accountRequest = JSON.stringify(body);
      return utf8Bytes(accountRequest) <= 512 ? { accountRequest } : rejected;
    }
  } else if (contact) {
    const group = target.startsWith("group:");
    const id = target.slice(6);
    if (action === withdrawFriend) {
      if (group || contact.status !== "outgoing" || contact.friendNotice ||
          !validInvitation(contact.invitation)) return rejected;
      if (!reply) return request({ operation: "friend_cancel", peer: target, invitation: contact.invitation });
      return reply.status === "committed" && data?.status === "none"
        ? resultView({ ...contact, status: "none", invitation: null, friendNotice: "friendRequestWithdrawn" }, fallback, catalogs)
        : rejected;
    }
    if (action === acceptContact || action === declineContact) {
      if (contact.friendNotice || contact.status !== (group ? "invited" : "incoming") ||
          !validInvitation(contact.invitation)) return rejected;
      if (!group && reply && (reply.status !== "committed" ||
          (action === acceptContact
            ? data?.status !== "friend" || data.friendship !== contact.invitation
            : data?.status !== "none"))) return rejected;
    }
    if (action === withdrawJoin) {
      if (!group || contact.status !== "requested" || contact.withdrawalRejected ||
          !validInvitation(contact.invitation)) return rejected;
      if (!reply) return request({operation: "group_join_cancel", group: id, invitation: contact.invitation});
      if (reply.status === "rejected")
        return resultView({...contact, withdrawalRejected: true}, fallback, catalogs);
      return reply.status === "committed" && data?.status === "cancelled"
        ? resultView({...contact, status: "cancelled", invitation: null}, fallback, catalogs) : rejected;
    }
    if (!data) {
      switch (action) {
        case "request-friend":
          return request({operation: "friend_request", peer: target});
        case "join-group":
          return request({operation: "group_join_request", group: id});
        case "save-group":
          return request({operation: "conversation_add", group: id});
        case acceptContact:
        case declineContact:
          const operation =
            (group ? "group_" : "friend_") + (action === acceptContact ? "accept" : "decline");
          return request(
            {operation, ...(group ? {group: id} : {peer: target}), invitation: contact.invitation});
        default:
          return rejected;
      }
    }
  }
  if (!data || typeof data.status !== "string" || data.status === "full") return rejected;
  if (["requested", "invited", "incoming", "outgoing"].includes(data.status) &&
      !validInvitation(data.invitation)) return rejected;
  return resultView(
    {
      kind: "contact",
      target,
      status: friendDecision && action === declineContact ? "declined" : data.status,
      name: typeof data.name === "string" ? data.name : contact?.name ?? "",
      invitation: validInvitation(data.invitation) ? data.invitation : null,
    },
    fallback, catalogs);
}

function validInvitation(value: JsonValue | undefined): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}
