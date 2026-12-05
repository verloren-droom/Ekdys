import { accountName, accountRoleLabel } from "./account-name.js";
import { parseJsonValue, type WidgetInput, type JsonValue } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { backToGroup, type GroupRequest } from "./group-members.js";

export const openAdmission = "open-group-admission";

export const syncAdmission = "sync-group-admission";
const more = "more-group-admission";
const enable = "enable-group-requests";
const disable = "disable-group-requests";
const confirmDisable = "confirm-disable-group-requests";
const backToPending = "back-to-group-pending";
const approve = "approve-group-request";
const decline = "decline-group-request";
const cancelInvite = "cancel-group-invite";
const rowsPerView = 4;

type PendingEntry = { peer: string; name: string; invitation: number; status: "invited" | "requested" };
export type AdmissionPanel = {
  entries: PendingEntry[];
  joinRequestsEnabled: boolean;
  nextAfter: number | null;
  offset: number;
  stage?: "disable" | { invitation: number; outcome?: "full" | "rejected" };
};

export type AdmissionMessages = Record<
  | "groupDetails" | "groupAdmission" | "moreGroupPending"
  | "enableGroupRequests" | "disableGroupRequests" | "confirmDisableGroupRequests"
  | "groupRequestsEnabled" | "groupRequestsDisabled" | "noGroupPending"
  | "groupJoinRequest" | "groupInvite" | "groupPending" | "approveGroupRequest"
  | "declineGroupRequest" | "cancelGroupInvite" | "groupFull" | "groupReviewRejected", string
>;

const rejected = { actionRejected: true as const };
const rowId = (entry: PendingEntry) => "group-pending-" + entry.invitation;
const visibleEntries = ({ entries, offset }: AdmissionPanel) => entries.slice(offset, offset + rowsPerView);

function pendingFor(value: Record<string, JsonValue> | null, after: number): AdmissionPanel | null {
  const enabled = value?.joinRequestsEnabled;
  if (typeof enabled !== "boolean" || !Array.isArray(value?.entries) || value.entries.length > 8) return null;
  const entries: PendingEntry[] = [];
  const peers = new Set<string>();
  let last = after;
  for (const row of value.entries) {
    if (!row || typeof row !== "object" || Array.isArray(row) || typeof row.peer !== "string" ||
        !/^user:[a-f0-9]{32}$/u.test(row.peer) || peers.has(row.peer) ||
        typeof row.invitation !== "number" || !Number.isSafeInteger(row.invitation) || row.invitation <= last ||
        (row.status !== "invited" && !(row.status === "requested" && enabled))) return null;
    entries.push({ peer: row.peer, name: accountName(value, row.peer), invitation: row.invitation, status: row.status });
    peers.add(row.peer);
    last = row.invitation;
  }
  const nextAfter = value.nextAfter;
  return nextAfter === null || (entries.length === 8 && nextAfter === last)
    ? { entries, joinRequestsEnabled: enabled, nextAfter, offset: 0 } : null;
}

export function admissionAction(input: WidgetInput, panel: AdmissionPanel | undefined, owner: boolean, request: GroupRequest):
  AdmissionPanel | ReturnType<GroupRequest> | typeof rejected {
  const action = input.event?.action;
  const result = input.accountResult;
  const raw = result && "value" in result ? parseJsonValue(result.value) : null;
  const data = raw && typeof raw === "object" && !Array.isArray(raw) ? raw : null;
  const recheck = action === backToPending && typeof panel?.stage === "object" && panel.stage.outcome === "rejected";
  if (action === openAdmission || recheck ||
      (panel && !panel.stage && (action === syncAdmission || action === more))) {
    if (action === more && panel && panel.offset + rowsPerView < panel.entries.length) {
      return { ...panel, offset: panel.offset + rowsPerView };
    }
    const after = action === more ? panel?.nextAfter : 0;
    if (after === null || after === undefined) return rejected;
    if (!result) return request("group_pending", { after });
    const updated = result.status === "read" ? pendingFor(data, after) : null;
    if (!updated) return rejected;
    return action === syncAdmission && panel && panel.offset < updated.entries.length
      ? { ...updated, offset: panel.offset } : updated;
  }
  if (!panel) return rejected;
  const { stage, ...pending } = panel;
  if (action === backToPending && stage && !result) return pending;
  if (action === disable && owner && !stage && panel.joinRequestsEnabled && !result) {
    return { ...panel, stage: "disable" };
  }
  if (owner && (action === enable && !stage && !panel.joinRequestsEnabled ||
      action === confirmDisable && stage === "disable" && panel.joinRequestsEnabled)) {
    const enabled = action === enable;
    if (!result) return request("group_join_settings", { enabled });
    if (data?.joinRequestsEnabled !== enabled) return rejected;
    return enabled ? { ...pending, joinRequestsEnabled: true } :
      { ...pending, joinRequestsEnabled: false, offset: 0, entries: pending.entries.filter(entry => entry.status === "invited") };
  }
  if (!stage && !result) {
    const entry = visibleEntries(panel).find(entry => rowId(entry) === action);
    return entry ? { ...panel, stage: { invitation: entry.invitation } } : rejected;
  }
  if (!stage || stage === "disable" || stage.outcome === "rejected") return rejected;
  const entry = visibleEntries(panel).find(entry => entry.invitation === stage.invitation);
  if (!entry) return rejected;
  const { peer, invitation, status } = entry;
  const reviewing = status === "requested" && (action === approve || action === decline);
  if (!reviewing && !(status === "invited" && action === cancelInvite)) return rejected;
  if (!result) {
    return reviewing ? request("group_join_review", { peer, invitation, approved: action === approve }) :
      request("group_cancel", { peer, invitation });
  }
  if (result.status === "rejected") return { ...panel, stage: { invitation, outcome: "rejected" } };
  if (action === approve && result.status === "read" && data?.status === "full")
    return { ...panel, stage: { invitation, outcome: "full" } };
  const expected = reviewing ? (action === approve ? "approved" : "declined") : "cancelled";
  if (result.status !== "committed" || data?.status !== expected) return rejected;
  const entries = pending.entries.filter(item => item.invitation !== invitation);
  const offset = pending.offset < entries.length ? pending.offset : Math.max(0, pending.offset - rowsPerView);
  return { ...pending, entries, offset };
}

export function admissionView(panel: AdmissionPanel, owner: boolean, name: string, messages: AdmissionMessages) {
  const { stage } = panel;
  const action = (id: string, label: keyof AdmissionMessages) => ({ id, label: messages[label] });
  const title = messages.groupAdmission + " · " + name;
  if (stage === "disable") {
    return {
      text: messages.confirmDisableGroupRequests,
      actions: [action(backToPending, "groupPending"), action(confirmDisable, "disableGroupRequests")],
      items: [{ id: "group-name", text: name }],
    };
  }
  const describe = (entry: PendingEntry) =>
    accountRoleLabel(messages[entry.status === "requested" ? "groupJoinRequest" : "groupInvite"], entry.name);
  if (stage) {
    const entry = panel.entries.find(entry => entry.invitation === stage.invitation)!;
    const decision = entry.status === "requested"
      ? [action(approve, "approveGroupRequest"), action(decline, "declineGroupRequest")]
      : [action(cancelInvite, "cancelGroupInvite")];
    return {
      text: stage.outcome === "rejected" ? messages.groupReviewRejected : stage.outcome === "full" ? messages.groupFull : title,
      actions: [action(backToPending, "groupPending"), ...(stage.outcome === "rejected" ? [] : decision)],
      items: [{ id: rowId(entry), text: describe(entry) }],
    };
  }
  return {
    text: title,
    actions: [
      action(backToGroup, "groupDetails"),
      ...(owner ? [panel.joinRequestsEnabled ? action(disable, "disableGroupRequests") :
        action(enable, "enableGroupRequests")] : []),
      ...visibleEntries(panel).map(entry => ({ id: rowId(entry), label: describe(entry) })),
      ...(panel.offset + rowsPerView < panel.entries.length || panel.nextAfter !== null
        ? [action(more, "moreGroupPending")] : []),
    ],
    items: [
      { id: "group-requests-setting", text: panel.joinRequestsEnabled ? messages.groupRequestsEnabled : messages.groupRequestsDisabled },
      ...(panel.entries.length === 0 ? [{ id: "group-pending-empty", text: messages.noGroupPending }] : []),
    ],
  };
}
