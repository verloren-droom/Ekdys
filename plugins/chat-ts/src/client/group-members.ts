import { accountName, accountRoleLabel } from "./account-name.js";
import { displayTitle, parseJsonValue, type WidgetInput, type WidgetView, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { canManageMember, isAssignableGroupRole, type GroupRole } from "../shared/group-roles.js";
import { contactId } from "./contact-id.js";

export const manageMembers = "manage-group-members";
export const backToGroup = "back-to-group-details";

const invite = "invite-group-member";
const submitInvite = "submit-group-invite";
const backToMembers = "back-to-group-members";
const previous = "previous-managed-members";
const more = "more-managed-members";
const confirm = "confirm-member-change";
const pageSize = 4;

export type GroupMember = { id: string; name: string; role: GroupRole };
export type GroupDetails = { name: string; role: GroupRole; members: GroupMember[] };
export type GroupRequest = (operation: string, fields?: Record<string, JsonValue>) => { accountRequest: string };
type Change = "remove-group-member" | "promote-group-member" | "demote-group-member" | "transfer-group";
type Notice = "groupInviteSaved" | "groupInvitePendingReview" | "groupInviteFull" | "groupInviteRejected" | "groupMemberChanged";
type Stage =
  | { kind: "invite" }
  | { kind: "member"; id: string; change?: Change }
  | { kind: "notice"; text: Notice; id: string }
  | { kind: "rejected" };
export type MembersPanel = { page: number; stage?: Stage };

export type MembersMessages = Record<
  | "groupDetails" | "groupOwner" | "groupAdmin" | "groupMember" | "manageGroupMembers"
  | "moreGroupMembers" | "previousGroupMembers" | "findUser" | "groupInviteMember"
  | "backToGroupMembers" | "noManageableMembers" | "groupRemoveMember" | "groupPromoteMember"
  | "groupDemoteMember" | "groupTransferOwner" | "confirmGroupRemove" | "confirmGroupTransfer"
  | "confirmGroupRole" | "confirmGroupMemberChange" | "groupMemberChangeRejected"
  | Notice, string
>;

const rejected = { actionRejected: true as const };
const labels = {
  "remove-group-member": "groupRemoveMember",
  "promote-group-member": "groupPromoteMember",
  "demote-group-member": "groupDemoteMember",
  "transfer-group": "groupTransferOwner",
} as const;

export function parseGroupDetails(value: JsonValue, caller: string): GroupDetails | null {
  if (!value || typeof value !== "object" || Array.isArray(value) || value.status !== "member" ||
      !displayTitle(value.name, 80) || !groupRole(value.role) || !Array.isArray(value.members) ||
      value.members.length < 1 || value.members.length > 16) return null;
  const members: GroupMember[] = [];
  const ids = new Set<string>();
  for (const row of value.members) {
    if (!row || typeof row !== "object" || Array.isArray(row) || typeof row.id !== "string" ||
        !/^user:[a-f0-9]{32}$/u.test(row.id) || !groupRole(row.role) || ids.has(row.id)) return null;
    ids.add(row.id);
    members.push({ id: row.id.slice(5), name: accountName(value, row.id), role: row.role });
  }
  return members.filter(member => member.role === "owner").length === 1 &&
    members.some(member => member.id === caller && member.role === value.role)
    ? { name: value.name, role: value.role, members } : null;
}

function groupRole(value: unknown): value is GroupRole {
  return value === "owner" || isAssignableGroupRole(value);
}

export function memberLabel(member: GroupMember, messages: MembersMessages): string {
  const role = member.role === "owner" ? messages.groupOwner : member.role === "admin" ? messages.groupAdmin : messages.groupMember;
  return accountRoleLabel(role, member.name);
}

const manageable = (details: GroupDetails, caller: string) =>
  details.members.filter(member => member.id !== caller && canManageMember(details.role, member.role));
const rowId = (index: number) => "manage-member-" + index;

function changes(actor: GroupRole, member: GroupMember): Change[] {
  if (!canManageMember(actor, member.role)) return [];
  return actor === "owner" ? [
    member.role === "admin" ? "demote-group-member" : "promote-group-member", "transfer-group", "remove-group-member",
  ] : ["remove-group-member"];
}

export function membersAction(input: WidgetInput, panel: MembersPanel, details: GroupDetails, caller: string, request: GroupRequest):
  { details: GroupDetails; management?: MembersPanel } | ReturnType<GroupRequest> | typeof rejected {
  const { page, stage } = panel;
  const action = input.event?.action;
  const result = input.accountResult;
  const update = (next: MembersPanel) => ({ details, management: next });
  const candidates = manageable(details, caller);
  if (!stage && !result) {
    if (action === invite) return update({ page, stage: { kind: "invite" } });
    if (action === previous && page > 0) return update({ page: page - 1 });
    if (action === more && (page + 1) * pageSize < candidates.length) return update({ page: page + 1 });
    const member = candidates.slice(page * pageSize, (page + 1) * pageSize)
      .find((_, index) => rowId(page * pageSize + index) === action);
    if (member) return update({ page, stage: { kind: "member", id: member.id } });
    return rejected;
  }
  if (action === backToMembers && stage && !result) return update({ page });
  const raw = result && "value" in result ? parseJsonValue(result.value) : null;
  if (stage?.kind === "invite" && action === submitInvite) {
    const id = contactId(input.event?.value, "user");
    if (!id || details.members.some(member => member.id === id)) return rejected;
    if (!result) return request("group_invite", { peer: "user:" + id });
    if (result.status === "rejected") return update({ page, stage: { kind: "notice", id, text: "groupInviteRejected" } });
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return rejected;
    const numbered = typeof raw.invitation === "number" && Number.isSafeInteger(raw.invitation) && raw.invitation > 0;
    const text = raw.status === "invited" && numbered ? "groupInviteSaved" :
      result.status === "read" && raw.status === "requested" && numbered ? "groupInvitePendingReview" :
      result.status === "read" && raw.status === "full" ? "groupInviteFull" : null;
    return text ? update({ page, stage: { kind: "notice", id, text } }) : rejected;
  }
  if (stage?.kind !== "member") return rejected;
  const target = candidates.find(member => member.id === stage.id);
  if (!target || !isAssignableGroupRole(target.role)) return rejected;
  const allowed = changes(details.role, target);
  if (stage.change === undefined) {
    const change = allowed.find(change => change === action);
    return change && !result ? update({ page, stage: { ...stage, change } }) : rejected;
  }
  const change = stage.change;
  if (action !== confirm || !allowed.includes(change)) return rejected;
  const fields = { peer: "user:" + target.id, expectedRole: target.role };
  const role = change === "promote-group-member" ? "admin" : "member";
  if (!result) {
    if (change === "remove-group-member") return request("group_remove", fields);
    if (change === "transfer-group") return request("group_transfer", fields);
    return request("group_role", { ...fields, role });
  }
  if (result.status === "rejected") return update({ page, stage: { kind: "rejected" } });
  if (result.status !== "committed") return rejected;
  const updated = parseGroupDetails(raw, caller);
  if (!updated) return rejected;
  const actual = updated.members.find(member => member.id === target.id)?.role;
  if (change === "transfer-group")
    return actual === "owner" && updated.role === "member" ? { details: updated } : rejected;
  const removed = change === "remove-group-member";
  const permitted = removed ? canManageMember(updated.role, target.role) : updated.role === "owner";
  if (!permitted || actual !== (removed ? undefined : role)) return rejected;
  return {
    details: updated,
    management: {
      page: Math.min(page, Math.max(0, Math.ceil(manageable(updated, caller).length / pageSize) - 1)),
      stage: { kind: "notice", id: target.id, text: "groupMemberChanged" },
    },
  };
}

type MembersView = Pick<WidgetView, "text" | "actions" | "input"> & { items: { id: string; text: string }[] };

export function membersView(panel: MembersPanel, details: GroupDetails, caller: string, messages: MembersMessages): MembersView {
  const { page, stage } = panel;
  const action = (id: string, label: keyof MembersMessages) => ({ id, label: messages[label] });
  const back = action(backToMembers, "backToGroupMembers");
  const title = messages.manageGroupMembers + " · " + details.name;
  switch (stage?.kind) {
    case "invite":
      return { text: messages.groupInviteMember, actions: [back], items: [],
        input: { id: submitInvite, label: messages.findUser, maxBytes: 37 } };
    case "notice":
      return { text: messages[stage.text], actions: [back], items: [{ id: "account", text: stage.id }] };
    case "rejected":
      return { text: messages.groupMemberChangeRejected, actions: [action(backToGroup, "groupDetails")], items: [] };
    case "member": {
      const target = details.members.find(member => member.id === stage.id)!;
      const change = stage.change;
      const text = change === "remove-group-member" ? messages.confirmGroupRemove :
        change === "transfer-group" ? messages.confirmGroupTransfer : change ? messages.confirmGroupRole : title;
      return {
        text, items: [{ id: "account", text: memberLabel(target, messages) }],
        actions: [back, ...(change ? [action(confirm, labels[change])] :
          changes(details.role, target).map(change => action(change, labels[change])))],
      };
    }
    default: {
      const candidates = manageable(details, caller);
      const rows = candidates.slice(page * pageSize, (page + 1) * pageSize);
      return {
        text: title,
        items: rows.length ? [] : [{ id: "no-members", text: messages.noManageableMembers }],
        actions: [
          action(backToGroup, "groupDetails"),
          { ...action(invite, "groupInviteMember"), icon: "personAdd" },
          ...rows.map((member, index) => ({ id: rowId(page * pageSize + index), label: memberLabel(member, messages) })),
          ...(page > 0 ? [action(previous, "previousGroupMembers")] : []),
          ...((page + 1) * pageSize < candidates.length ? [action(more, "moreGroupMembers")] : []),
        ],
      };
    }
  }
}
