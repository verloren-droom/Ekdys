import { type WidgetHandler, type WidgetInput, type JsonValue, parseJsonValue } from "@ekdys/plugin-sdk";
import { CONTACT_SEARCH_PAGE_SIZE, FRIEND_PAGE_SIZE, MAX_FRIENDS, MAX_GROUP_MEMBERS } from "../shared/limits.js";
import { accountName } from "./account-name.js";
import { connected, resumableConversation } from "./connected.js";
import { contactId } from "./contact-id.js";
import {
  type Contact, type FormState, type GroupForm, type Requests, type RequestDirection, type SearchForm,
  acceptContact, addContacts, availableContactActions, categoryId, closeId, createGroup,
  declineContact, friendId, moreContacts, moreFriends, moreRequests, receivedRequests, sentRequests, syncRequests,
  withdrawFriend, withdrawJoin,
} from "./contacts.js";
import { formView, resultView } from "./social-view.js";

type Reply = WidgetInput["accountResult"];
type Payload = ReturnType<WidgetHandler>["payload"];
const rejected = { actionRejected: true as const };
const request = (value: JsonValue) => ({ accountRequest: JSON.stringify(value) });

function validInvitation(value: JsonValue | undefined): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

function object(value: JsonValue|undefined): Record<string, JsonValue> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("invalid_chat_result");
  return value;
}

function requestPage(
  data: Record<string, JsonValue>, direction: RequestDirection, after: string | null,
): Requests | null {
  if (!Array.isArray(data.entries) || data.entries.length > FRIEND_PAGE_SIZE) return null;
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
  if (nextAfter !== null && (entries.length !== FRIEND_PAGE_SIZE || nextAfter !== previous)) return null;
  return { kind: "requests", direction, entries, next: nextAfter };
}

function searchContacts(
  form: SearchForm, action: string, value: string | undefined, result: WidgetInput["accountResult"],
  self: string,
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
    formView({...form, search: {query, results, next}});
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
  if (!Array.isArray(entries) || entries.length > CONTACT_SEARCH_PAGE_SIZE ||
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

function friendsPage(form: GroupForm, reply: Reply, self: string): Payload {
  if (!reply) return request({ operation: "friend_list", status: "friend", after: form.next });
  if (reply.status !== "read") return rejected;
  const data = object(parseJsonValue(reply.value));
  const { entries, nextAfter } = data;
  if (!Array.isArray(entries) || entries.length > FRIEND_PAGE_SIZE ||
      form.friends.length + entries.length > MAX_FRIENDS) return rejected;
  const friends = form.friends.slice();
  let previous = form.next;
  for (const entry of entries) {
    const { peer, status } = object(entry);
    if (status !== "friend" || typeof peer !== "string" || !/^user:[a-f0-9]{32}$/u.test(peer) ||
        peer === self || (previous !== null && peer <= previous)) return rejected;
    friends.push({ peer, name: accountName(data, peer) });
    previous = peer;
  }
  if (nextAfter !== null && (entries.length !== FRIEND_PAGE_SIZE || nextAfter !== previous)) return rejected;
  return formView({ ...form, friends, next: nextAfter });
}

function groupAction(
  form: GroupForm, action: string, value: string | undefined, reply: Reply, self: string,
): Payload {
  if (action === moreFriends && form.next) return friendsPage(form, reply, self);
  if (action === "select-member") {
    const index = form.friends.findIndex((_, i) => friendId(i) === value);
    if (index === -1 || reply) return rejected;
    const selected = form.selected.includes(index)
      ? form.selected.filter(i => i !== index) : [...form.selected, index];
    if (selected.length >= MAX_GROUP_MEMBERS) return rejected;
    return formView({ ...form, selected });
  }
  if (action !== "group-name" || !value?.trim()) return rejected;
  if (!reply) return request({
    operation: "group_create", group: form.group, name: value.trim(),
    ...(form.selected.length ? { invitees: form.selected.map(index => form.friends[index]!.peer) } : {}),
  });
  if (!("value" in reply)) return rejected;
  const data = object(parseJsonValue(reply.value));
  if (data.status !== "member" || data.role !== "owner" || data.name !== value.trim()) return rejected;
  return resultView({ kind: "contact", target: "group:" + form.group, status: "member",
    name: data.name, invitation: null });
}

function changeContact(contact: Contact, action: string, reply: Reply):
  Contact | ReturnType<typeof request> | typeof rejected {
  if (!availableContactActions(contact).some(id => id === action)) return rejected;
  const { target, invitation } = contact;
  const group = target.startsWith("group:");
  const id = target.slice(6);
  const decision = action === acceptContact || action === declineContact;
  if ((decision || action === withdrawFriend || action === withdrawJoin) && !validInvitation(invitation)) return rejected;
  if (!reply) {
    switch (action) {
      case "request-friend": return request({ operation: "friend_request", peer: target });
      case withdrawFriend: return request({ operation: "friend_cancel", peer: target, invitation });
      case "join-group": return request({ operation: "group_join_request", group: id });
      case withdrawJoin: return request({ operation: "group_join_cancel", group: id, invitation });
      case "save-group": return request({ operation: "conversation_add", group: id });
      case acceptContact:
      case declineContact: {
        const operation = (group ? "group_" : "friend_") + (action === acceptContact ? "accept" : "decline");
        return request({ operation, ...(group ? { group: id } : { peer: target }), invitation });
      }
      default: return rejected;
    }
  }
  if (reply.status === "rejected") {
    if (!group && (decision || action === withdrawFriend)) return { ...contact, friendNotice: "friendRequestChanged" };
    if (action === withdrawJoin) return { ...contact, withdrawalRejected: true };
  }
  if (!("value" in reply)) return rejected;
  const data = object(parseJsonValue(reply.value));
  const { status } = data;
  if (typeof status !== "string" || status === "full") return rejected;
  if (action === withdrawFriend) {
    return reply.status === "committed" && status === "none"
      ? { ...contact, status, invitation: null, friendNotice: "friendRequestWithdrawn" } : rejected;
  }
  if (action === withdrawJoin) {
    return reply.status === "committed" && status === "cancelled" ? { ...contact, status, invitation: null } : rejected;
  }
  if (decision) {
    if (reply.status !== "committed") return rejected;
    if (action === acceptContact) {
      if (group ? status !== "member" : status !== "friend" || data.friendship !== invitation) return rejected;
    } else if (status !== (group ? "declined" : "none")) return rejected;
  }
  if (["requested", "invited", "incoming", "outgoing"].includes(status) && !validInvitation(data.invitation)) return rejected;
  return {
    kind: "contact", target, status: action === declineContact ? "declined" : status,
    name: typeof data.name === "string" ? data.name : contact.name,
    invitation: validInvitation(data.invitation) ? data.invitation : null,
  };
}

function updateSearch(form: SearchForm, action: string, value: string | undefined, reply: Reply): Payload {
  const { search } = form;
  if (!search) return rejected;
  const index = search.results.findIndex((_, i) => "result-" + i === value);
  const selected = search.results[index];
  if (!selected) return rejected;
  const result = changeContact(selected, action, reply);
  if (!("kind" in result)) return result;
  const { friendNotice, ...contact } = result;
  const updated = result.status === "declined" && !result.target.startsWith("group:")
    ? { ...contact, status: "none" } : result.status === "cancelled"
    ? { ...contact, status: "available" } : friendNotice === "friendRequestWithdrawn" ? contact : result;
  const results = search.results.slice();
  results[index] = updated;
  return formView({ ...form, search: { ...search, results } });
}

function updateRequests(requests: Requests, action: string, value: string | undefined, reply: Reply): Payload {
  const selected = requests.entries.find((_, i) => value === "r" + i);
  if (!selected) return rejected;
  const result = changeContact({
    kind: "contact", target: selected.peer, name: selected.name,
    status: requests.direction, invitation: selected.invitation,
  }, action, reply);
  if (!("kind" in result)) return result;
  const { friendNotice: notice } = result;
  const { notice: _notice, ...list } = requests;
  const entries = notice === "friendRequestChanged" ? list.entries : list.entries.filter(entry => entry !== selected);
  return resultView({ ...list, entries, ...(notice ? { notice } : {}) });
}

function listRequests(direction: RequestDirection, after: string | null, reply: Reply): Payload {
  if (!reply) return request({ operation: "friend_list", status: direction, after });
  if (reply.status !== "read") return rejected;
  const page = requestPage(object(parseJsonValue(reply.value)), direction, after);
  return page ? resultView(page) : rejected;
}

function socialAction(
  state: FormState | null, event: NonNullable<WidgetInput["event"]>, account: NonNullable<WidgetInput["account"]>,
  reply: Reply,
): Payload {
  const { action, value } = event;
  if (action === "requests") return listRequests("incoming", null, reply);
  if (action === createGroup) return friendsPage({
    page: createGroup, friends: [], selected: [], group: account.requestId, next: null,
  }, reply, account.id);
  if (action === addContacts) return formView({ page: addContacts, category: "users" });
  if (!state) return rejected;
  if ("page" in state) {
    if (state.page === createGroup) return groupAction(state, action, value, reply, account.id);
    if (action === categoryId && (value === "users" || value === "groups")) {
      return formView({ page: addContacts, category: value });
    }
    if (action === "contact-query" || action === moreContacts) {
      return searchContacts(state, action, value, reply, account.id);
    }
    return updateSearch(state, action, value, reply);
  }
  if (state.kind === "requests") {
    if (action === moreRequests) return state.next ? listRequests(state.direction, state.next, reply) : rejected;
    if (action === receivedRequests) return listRequests("incoming", null, reply);
    if (action === sentRequests) return listRequests("outgoing", null, reply);
    if (action === syncRequests) return listRequests(state.direction, null, reply);
    return updateRequests(state, action, value, reply);
  }
  const result = changeContact(state, action, reply);
  return "kind" in result ? resultView(result) : result;
}

function incomingRequest(state: FormState | null, value: string | undefined) {
  if (!state) return false;
  if ("kind" in state) return state.kind === "contact" ? state.status === "incoming" : state.direction === "incoming";
  return state.page === addContacts && value?.startsWith("result-") &&
    state.search?.results[Number(value.slice(7))]?.status === "incoming";
}

export function social(input: WidgetInput): Payload | undefined {
  const { event, account, accountResult, state } = input;
  if (!event || !account) return;
  const { action, value } = event;
  const objectState = state && typeof state === "object" && !Array.isArray(state) ? state : null;
  const current = objectState && ("page" in objectState || "kind" in objectState) ? objectState as FormState : null;
  if (!current && action !== createGroup && action !== addContacts && action !== "requests") return;
  const previous = objectState && "dialogReturn" in objectState
    ? objectState.dialogReturn ?? null : resumableConversation(state);
  if (action === closeId) return connected({ ...input, state: previous, event: null });
  const result = socialAction(current, event, account, accountResult);
  if (!previous || typeof previous !== "object" || Array.isArray(previous) || !("view" in result) ||
      !result.state || typeof result.state !== "object" || Array.isArray(result.state)) return result;
  const decided = accountResult?.status === "committed" && (action === acceptContact || action === declineContact) &&
    incomingRequest(current, value);
  const dialogReturn = decided && typeof previous.incoming === "number"
    ? { ...previous, incoming: Math.max(0, previous.incoming - 1) } : previous;
  return { ...result, state: { ...result.state, dialogReturn } };
}
