import { MAX_GROUP_MEMBERS, MAX_GROUP_NAME_BYTES, GROUP_PENDING_PAGE_SIZE } from "../shared/limits.js";
import { attachmentCommand, commitAttachments, attachmentTransfer, selectAttachment, selectAttachmentPart } from "./attachments.js";
import { batchCommand, commitBatch, selectBatch, stageBatch } from "./attachment_batches.js";
import { isDisplayTitle, parseJsonValue, type DataInput } from "@ekdys/plugin-sdk";
import { applyMessage, conversationWindow, directorySummary, eraseMessages, markRead, messageCommand, parseMessages, preview, unread, type Message } from "./message.js";
import { mentionedAccounts } from "../shared/mentions.js";
import { canManageMember, isAssignableGroupRole, type AssignableGroupRole, type GroupRole } from "../shared/group-roles.js";
import { messageText } from "../shared/text.js";
import { account, cursor, exact, groupId, identifier, invalid, object, positiveSequence, reply, select, type Fields } from "./records.js";
import { MODERATION, guardsMessage, messagePolicy, attachmentPolicy } from "./moderation.js";
import { FirstPage } from "./page.js";
import { areFriends, FRIENDS_RECORD } from "./friends.js";

const MAX_JOIN_REQUESTS = 8;

type Member = { id: string; role: GroupRole; joinedThrough: number; readThrough: number };
type Invite = { id: string; invitation: number };
type Group = {
  name: string;
  members: Member[];
  invites: Invite[];
  latestInvitation: number;
  messages: Message<string>[];
  // Absence is invite-only. The queue holds no member slots until approval.
  joinRequests?: Invite[];
};

function name(value: unknown): value is string {
  return messageText(value, MAX_GROUP_NAME_BYTES) && value === value.trim() &&
    /[\p{L}\p{N}\p{P}\p{S}]/u.test(value) && !/\p{Cf}/u.test(value.replaceAll("\u200d", ""));
}

function group(value: string): Group | "closed" {
  const parsed = parseJsonValue(value);
  if (parsed === "closed") return parsed;
  const state = object(parsed);
  const { name: title, members, invites, latestInvitation, joinRequests } = state;
  const optional = Object.hasOwn(state, "joinRequests") ? ["joinRequests"] : [];
  if (!exact(state, "name", "members", "invites", "latestInvitation", "messages", ...optional) ||
      !name(title) || !cursor(latestInvitation) || !Array.isArray(members) ||
      !Array.isArray(invites) || members.length + invites.length > MAX_GROUP_MEMBERS ||
      (optional.length !== 0 && (!Array.isArray(joinRequests) || joinRequests.length > MAX_JOIN_REQUESTS))) invalid();

  const messages = parseMessages(state.messages, identifier);
  const participants = new Set<string>();
  const invitations = new Set<number>();
  const roster = members.map((raw): Member => {
    const member = object(raw);
    const { id, role, joinedThrough, readThrough } = member;
    if (!exact(member, "id", "role", "joinedThrough", "readThrough") ||
        !identifier(id) || participants.has(id) || (role !== "owner" && !isAssignableGroupRole(role)) ||
        !cursor(readThrough, messages.length) || !cursor(joinedThrough, readThrough)) invalid();
    participants.add(id);
    return { id, role, joinedThrough, readThrough };
  });
  if (roster.filter(member => member.role === "owner").length !== 1) invalid();
  const maximumInvitation = latestInvitation;
  function parsePending(raw: Parameters<typeof object>[0]): Invite {
    const entry = object(raw);
    const { id, invitation: sequence } = entry;
    if (!exact(entry, "id", "invitation") || !identifier(id) || participants.has(id) ||
        !positiveSequence(sequence, maximumInvitation) || invitations.has(sequence)) invalid();
    participants.add(id);
    invitations.add(sequence);
    return { id, invitation: sequence };
  }
  const pending = invites.map(parsePending);
  const requests = Array.isArray(joinRequests) ? joinRequests.map(parsePending) : undefined;
  return {
    name: title, members: roster, invites: pending, latestInvitation, messages,
    ...(requests === undefined ? {} : { joinRequests: requests }),
  };
}

export function eraseGroupAccount(value: string, target: string): Group | "owner" | undefined {
  const state = group(value);
  if (state === "closed") return undefined;
  if (state.members.some(member => member.id === target && member.role === "owner")) return "owner";
  const members = state.members.filter(member => member.id !== target);
  const invites = state.invites.filter(entry => entry.id !== target);
  const joinRequests = state.joinRequests?.filter(entry => entry.id !== target);
  const changed = eraseMessages(state.messages, target);
  if (!changed && members.length === state.members.length && invites.length === state.invites.length &&
      joinRequests?.length === state.joinRequests?.length) return undefined;
  return { ...state, members, invites, ...(joinRequests === undefined ? {} : { joinRequests }) };
}

type GroupCommand =
  | { operation: "group_create"; name: string; invitees: string[] }
  | { operation: "group_rename"; name: string }
  | { operation: "group_lookup" | "group_status" | "group_leave" | "group_disband" | "group_join_request" }
  | { operation: "group_join_settings"; enabled: boolean }
  | { operation: "group_join_review"; peer: string; invitation: number; approved: boolean }
  | { operation: "group_pending"; after: number }
  | { operation: "group_invite"; peer: string }
  | { operation: "group_remove" | "group_transfer"; peer: string; expectedRole: AssignableGroupRole }
  | { operation: "group_cancel"; peer: string; invitation: number }
  | { operation: "group_accept" | "group_decline" | "group_join_cancel"; invitation: number }
  | { operation: "group_role"; peer: string; role: AssignableGroupRole; expectedRole: AssignableGroupRole };

function command(fields: Fields): GroupCommand | ReturnType<typeof messageCommand> {
  const { operation } = fields;
  switch (operation) {
    case "group_create": {
      const hasInvitees = Object.hasOwn(fields, "invitees");
      if (!exact(fields, "operation", "group", "name", ...(hasInvitees ? ["invitees"] : [])) ||
          !name(fields.name) || !isDisplayTitle(fields.name, MAX_GROUP_NAME_BYTES)) invalid();
      if (!hasInvitees) return { operation, name: fields.name, invitees: [] };
      const { invitees } = fields;
      if (!Array.isArray(invitees) || invitees.length === 0 || invitees.length >= MAX_GROUP_MEMBERS) invalid();
      const peers = invitees.map(peer => account(peer, "user:"));
      if (new Set(peers).size !== peers.length) invalid();
      return { operation, name: fields.name, invitees: peers };
    }
    case "group_rename":
      if (exact(fields, "operation", "group", "name") && name(fields.name) &&
          isDisplayTitle(fields.name, MAX_GROUP_NAME_BYTES)) return { operation, name: fields.name };
      break;
    case "group_lookup":
    case "group_status":
    case "group_leave":
    case "group_disband":
    case "group_join_request":
      if (exact(fields, "operation", "group")) return { operation };
      break;
    case "group_join_settings":
      if (exact(fields, "operation", "group", "enabled") && typeof fields.enabled === "boolean") {
        return { operation, enabled: fields.enabled };
      }
      break;
    case "group_join_review":
      if (exact(fields, "operation", "group", "peer", "invitation", "approved") &&
          positiveSequence(fields.invitation) && typeof fields.approved === "boolean") {
        return { operation, peer: account(fields.peer, "user:"), invitation: fields.invitation, approved: fields.approved };
      }
      break;
    case "group_pending":
      if (exact(fields, "operation", "group", "after") && cursor(fields.after)) {
        return { operation, after: fields.after };
      }
      break;
    case "group_invite":
      if (exact(fields, "operation", "group", "peer")) return { operation, peer: account(fields.peer, "user:") };
      break;
    case "group_remove":
    case "group_transfer":
      if (exact(fields, "operation", "group", "peer", "expectedRole") && isAssignableGroupRole(fields.expectedRole)) {
        return { operation, peer: account(fields.peer, "user:"), expectedRole: fields.expectedRole };
      }
      break;
    case "group_cancel":
      if (exact(fields, "operation", "group", "peer", "invitation") && positiveSequence(fields.invitation)) {
        return { operation, peer: account(fields.peer, "user:"), invitation: fields.invitation };
      }
      break;
    case "group_accept":
    case "group_decline":
    case "group_join_cancel":
      if (exact(fields, "operation", "group", "invitation") && positiveSequence(fields.invitation)) {
        return { operation, invitation: fields.invitation };
      }
      break;
    case "group_role":
      if (exact(fields, "operation", "group", "peer", "role", "expectedRole") &&
          isAssignableGroupRole(fields.role) && isAssignableGroupRole(fields.expectedRole)) {
        return { operation, peer: account(fields.peer, "user:"), role: fields.role, expectedRole: fields.expectedRole };
      }
      break;
    default:
      return messageCommand(fields, "group");
  }
  return invalid();
}

function joined(id: string, through: number, role: GroupRole): Member {
  return { id, role, joinedThrough: through, readThrough: through };
}

function summary(state: Group, member: Member) {
  return {
    status: "member",
    name: state.name,
    role: member.role,
    members: state.members.map(({ id, role }) => ({ id: `user:${id}`, role })),
  };
}

function groupEntry(state: Group, caller: string, request: GroupCommand | ReturnType<typeof messageCommand>) {
  const { invites, joinRequests, members, messages } = state;
  const index = invites.findIndex(entry => entry.id === caller);
  const invited = invites[index];
  const requested = joinRequests?.find(entry => entry.id === caller);
  switch (request.operation) {
    case "group_status":
    case "group_lookup": {
      if (invited !== undefined) return reply({ status: "invited", name: state.name, invitation: invited.invitation });
      const lookup = request.operation === "group_lookup";
      if (requested !== undefined) {
        return reply({
          status: "requested",
          invitation: requested.invitation,
          ...(lookup ? { name: state.name } : {}),
        });
      }
      if (!lookup || joinRequests === undefined) invalid();
      return reply({ status: "available", name: state.name });
    }
    case "group_join_request":
      if (invited !== undefined) return reply({ status: "invited", invitation: invited.invitation });
      if (joinRequests === undefined) invalid();
      if (requested !== undefined) return reply({ status: "requested", invitation: requested.invitation });
      if (joinRequests.length === MAX_JOIN_REQUESTS || state.latestInvitation === Number.MAX_SAFE_INTEGER) {
        return reply({ status: "full" });
      }
      joinRequests.push({ id: caller, invitation: ++state.latestInvitation });
      return reply({ status: "requested", invitation: state.latestInvitation }, state);
    case "group_join_cancel":
      if (joinRequests === undefined || requested?.invitation !== request.invitation) invalid();
      joinRequests.splice(joinRequests.indexOf(requested), 1);
      return reply({ status: "cancelled" }, state);
    case "group_accept":
    case "group_decline": {
      if (invited?.invitation !== request.invitation) invalid();
      invites.splice(index, 1);
      if (request.operation === "group_decline") return reply({ status: "declined" }, state);
      const added = joined(caller, messages.length, "member");
      members.push(added);
      return reply(summary(state, added), state);
    }
  }
  return invalid();
}

function pendingEntries(state: Group, after: number) {
  type Pending = { id: string; status: "invited" | "requested" };
  const page = new FirstPage<number, Pending>(GROUP_PENDING_PAGE_SIZE);
  for (const { id, invitation } of state.invites) {
    if (invitation > after) page.add(invitation, { id, status: "invited" });
  }
  for (const { id, invitation } of state.joinRequests ?? []) {
    if (invitation > after) page.add(invitation, { id, status: "requested" });
  }
  return reply({
    joinRequestsEnabled: state.joinRequests !== undefined,
    ...page.project((invitation, { id, status }) => ({ peer: "user:" + id, invitation, status })),
  });
}

function memberGroup(value: string | null, caller: string) {
  if (value === null) return null;
  const state = group(value);
  if (state === "closed") return null;
  const member = state.members.find(entry => entry.id === caller);
  return member ? { state, member } : null;
}

export function memberGroupName(value: string | null, caller: string) {
  return memberGroup(value, caller)?.state.name;
}

export function groupSummary(value: string | null, caller: string) {
  const access = memberGroup(value, caller);
  if (!access) return null;
  const { state, member } = access;
  return { name: state.name,
    ...directorySummary(state.messages, caller, member.readThrough, member.joinedThrough) };
}

export function readGroupMetadata(
  operation: "group-overview" | "unread-by-key", id: unknown, caller: string, record: DataInput["record"],
) {
  if (!groupId(id)) invalid();
  if (record === undefined) return select(`group:${id}`);
  const access = memberGroup(record.value, caller);
  if (!access) invalid();
  const { state, member } = access;
  const count = String(unread(state.messages, caller, member.readThrough));
  return operation === "group-overview"
    ? reply({ name: state.name, role: member.role, count })
    : reply({ count });
}

export function groups(fields: Fields, caller: string, record: DataInput["record"], guards: DataInput["guards"]) {
  const id = fields.group;
  if (!groupId(id)) invalid();
  const guard = guards?.[0];
  const batch = batchCommand(fields, "group");
  if (batch !== undefined) {
    if (record === undefined) return selectBatch(batch, `group:${id}`);
    const value = (batch.operation === "attachment_publish" ? record : guard)?.value;
    if (value == null) invalid();
    const state = group(value);
    if (state === "closed") invalid();
    const member = state.members.find(entry => entry.id === caller);
    if (!member) invalid();
    if (batch.operation !== "attachment_publish") return stageBatch(batch, record, guards, state.messages, caller);
    const result = commitBatch(batch, guards, state.messages, caller, caller, id => "user:" + id, member.joinedThrough);
    return reply(result.response, result.messages === undefined ? null : { ...state, messages: result.messages });
  }
  const attachment = attachmentCommand(fields, "group");
  if (attachment !== undefined) {
    const conversationKey = `group:${id}`;
    if (record === undefined) return selectAttachment(attachment, conversationKey);
    const messageRecord = attachment.operation !== "attachment_append" && attachment.operation !== "attachment_cancel";
    const value = (messageRecord ? record : guard)?.value;
    if (value == null) invalid();
    const state = group(value);
    if (state === "closed") invalid();
    const member = state.members.find(entry => entry.id === caller);
    if (!member) invalid();
    const { joinedThrough } = member;
    if (attachment.operation === "attachment_read") {
      return selectAttachmentPart(attachment, conversationKey, state.messages, joinedThrough, id => id, record.fileTransferLimit);
    }
    if (attachment.operation !== "attachment_send") {
      return attachmentTransfer(attachment, record, state.messages, caller,
        attachment.operation === "attachment_slot" ? guard : guards?.[1], guard, guards?.[2]);
    }
    const result = commitAttachments(attachment, guards?.[1], guard, state.messages, caller, caller, id => "user:" + id, joinedThrough);
    return reply(result.response, result.messages === undefined ? null : { ...state, messages: result.messages });
  }
  const request = command(fields);
  const creatingWithInvites = request.operation === "group_create" && request.invitees.length > 0;
  if (creatingWithInvites && request.invitees.includes(caller)) invalid();
  if (record === undefined) {
    const guardKey = creatingWithInvites ? FRIENDS_RECORD : guardsMessage(request.operation) || request.operation === "conversation_window" ? MODERATION : undefined;
    return select(`group:${id}`, guardKey);
  }
  if (record.value === null) {
    if (request.operation !== "group_create") invalid();
    if (creatingWithInvites && (guard === undefined || !areFriends(guard.value, caller, request.invitees))) invalid();
    const owner = joined(caller, 0, "owner");
    const invites = request.invitees.map((id, index) => ({ id, invitation: index + 1 }));
    const state: Group = { name: request.name, members: [owner], invites, latestInvitation: invites.length, messages: [] };
    const result = summary(state, owner);
    return reply(creatingWithInvites ? {
      ...result,
      invites: invites.map(({ id, invitation }) => ({ peer: `user:${id}`, invitation })),
    } : result, state);
  }

  const state = group(record.value);
  if (state === "closed") invalid();
  const { members, invites, messages } = state;
  const member = members.find(entry => entry.id === caller);
  if (member === undefined) return groupEntry(state, caller, request);

  const displaySender = (sender: string) => `user:${sender}`;
  switch (request.operation) {
    case "group_create":
      if (creatingWithInvites || member.role !== "owner" || request.name !== state.name) invalid();
      return reply(summary(state, member));
    case "group_status":
      return reply(summary(state, member));
    case "group_lookup":
      return reply({ status: "member", name: state.name, role: member.role });
    case "group_accept":
    case "group_decline":
    case "group_join_cancel":
      return invalid();
    case "group_join_request":
      return reply({ status: "member" });
    case "group_rename":
      if (member.role === "member") invalid();
      if (state.name === request.name) return reply(summary(state, member));
      state.name = request.name;
      return reply(summary(state, member), state);
    case "group_join_settings": {
      if (member.role !== "owner") invalid();
      const enabled = state.joinRequests !== undefined;
      if (enabled === request.enabled) return reply({ joinRequestsEnabled: enabled });
      if (request.enabled) state.joinRequests = [];
      else delete state.joinRequests;
      return reply({ joinRequestsEnabled: request.enabled }, state);
    }
    case "group_pending":
      if (member.role === "member") invalid();
      return pendingEntries(state, request.after);
    case "group_join_review": {
      const pending = state.joinRequests;
      if (member.role === "member" || pending === undefined) invalid();
      const index = pending.findIndex(entry => entry.id === request.peer && entry.invitation === request.invitation);
      if (index === -1) invalid();
      if (request.approved && members.length + invites.length === MAX_GROUP_MEMBERS) {
        return reply({ status: "full" });
      }
      pending.splice(index, 1);
      if (request.approved) members.push(joined(request.peer, messages.length, "member"));
      return reply({ status: request.approved ? "approved" : "declined" }, state);
    }
    case "group_invite":
    case "group_cancel": {
      if (member.role === "member" || members.some(entry => entry.id === request.peer)) invalid();
      const index = invites.findIndex(entry => entry.id === request.peer);
      const pending = invites[index];
      if (request.operation === "group_cancel") {
        if (pending?.invitation !== request.invitation) invalid();
        invites.splice(index, 1);
        return reply({ status: "cancelled" }, state);
      }
      if (pending !== undefined) return reply({ status: "invited", invitation: pending.invitation });
      const requested = state.joinRequests?.find(entry => entry.id === request.peer);
      if (requested !== undefined) return reply({ status: "requested", invitation: requested.invitation });
      if (members.length + invites.length === MAX_GROUP_MEMBERS ||
          state.latestInvitation === Number.MAX_SAFE_INTEGER) return reply({ status: "full" });
      const added = { id: request.peer, invitation: ++state.latestInvitation };
      invites.push(added);
      return reply({ status: "invited", invitation: added.invitation }, state);
    }
    case "group_leave":
      if (member.role === "owner") invalid();
      members.splice(members.indexOf(member), 1);
      return reply({ status: "left" }, state);
    case "group_remove":
    case "group_role":
    case "group_transfer": {
      const index = members.findIndex(entry => entry.id === request.peer);
      const target = members[index];
      if (request.peer === caller || target?.role !== request.expectedRole ||
          !canManageMember(member.role, target.role) ||
          (request.operation !== "group_remove" && member.role !== "owner")) invalid();
      if (request.operation === "group_remove") {
        members.splice(index, 1);
      } else if (request.operation === "group_transfer") {
        member.role = "member";
        target.role = "owner";
      } else if (request.operation === "group_role") {
        if (target.role === request.role) return reply(summary(state, member));
        target.role = request.role;
      }
      return reply(summary(state, member), state);
    }
    case "group_disband":
      if (member.role !== "owner") invalid();
      return reply({ status: "disbanded" }, "closed");
    case "conversation_preview":
      return reply({ name: state.name, ...preview(messages, caller, member.readThrough,
        displaySender, member.joinedThrough, request.metadataOnly) });
    case "conversation_window": {
      const advanced = request.acknowledge && member.readThrough < messages.length;
      if (advanced) member.readThrough = messages.length;
      return reply(conversationWindow(messages, request.position, caller, member.readThrough, displaySender,
        member.joinedThrough, attachmentPolicy(guard), state.name, members.filter(m => m.id !== caller).map(m => m.id)), advanced ? state : null);
    }
    case "read_status":
    case "mark_read": {
      const readThrough = markRead(request, member.readThrough, messages.length);
      const response = { readThrough, unreadCount: unread(messages, caller, readThrough) };
      if (readThrough === member.readThrough) return reply(response);
      member.readThrough = readThrough;
      return reply(response, state);
    }
    default: {
      const policy = messagePolicy(guard, caller);
      const result = applyMessage(messages, request, caller, displaySender, member.joinedThrough, {
        ...policy,
        checkSend(text) {
          if (mentionedAccounts(text).some(id => !members.some(member => member.id === id))) return "mention_unavailable";
          return policy.checkSend(text);
        },
      });
      return reply(result.response, result.changed ? state : null);
    }
  }
}

export function manageGroup(id: string, close: boolean, record: DataInput["record"]) {
  if (record === undefined) return select(`group:${id}`);
  if (record.value === null) return reply({ status: "missing" });
  const state = group(record.value);
  if (state === "closed") return reply({ status: "disbanded" });
  if (close) return reply({ status: "disbanded" }, "closed");
  return reply({
    status: "active",
    name: state.name,
    members: state.members.map(({ id, role }) => ({ id: `user:${id}`, role })),
  });
}
