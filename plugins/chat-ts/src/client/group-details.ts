import { languageAlternatives, displayTitle, parseJsonValue, type WidgetInput, type WidgetLocalization, type WidgetView } from "../../../../sdk/ts/dist/ekdys-sdk.js";

import { admissionAction, admissionView, openAdmission, syncAdmission, type AdmissionMessages, type AdmissionPanel } from "./group-admission.js";
import { backToGroup, manageMembers, memberLabel, membersAction, membersView, parseGroupDetails,
  type GroupDetails, type GroupRequest, type MembersMessages, type MembersPanel } from "./group-members.js";

export const groupDetails = "group-details";
export const returnToChat = "return-to-chat";

const rename = "rename-group";
const submitName = "group-new-name";
const cancelEdit = "cancel-group-edit";
export const syncGroup = "sync-group-details";
const moreMembers = "more-group-members";
const previousMembers = "previous-group-members";
const leave = "leave-group";
const disband = "disband-group";
const confirmExit = "confirm-group-exit";
const pageSize = 8;

export type GroupPanel = {
  details: GroupDetails;
  page: number;
  mode?: "rename" | "leave" | "disband" | "unavailable";
  admission?: AdmissionPanel;
  management?: MembersPanel;
};
export type GroupMessages = AdmissionMessages & MembersMessages & Record<
  | "title" | "groupName" | "findGroup" | "backToConversation"
  | "groupIdentifier" | "renameGroup" | "leaveGroup" | "disbandGroup" | "cancelGroupEdit"
  | "confirmGroupLeave" | "confirmGroupDisband" | "groupDetailsUnavailable", string
>;

const rejected = { actionRejected: true as const };

export function groupAction(input: WidgetInput, id: string, caller: string, current?: GroupPanel):
  GroupPanel | { accountRequest: string } | typeof rejected | { exited: true } {
  const action = input.event?.action;
  const result = input.accountResult;
  const request: GroupRequest = (operation, fields) => ({ accountRequest: JSON.stringify({ operation, group: id, ...fields }) });
  const returning = action === backToGroup && current &&
    (current.admission && !current.admission.stage ||
      current.management && (!current.management.stage || current.management.stage.kind === "rejected"));
  if (action === groupDetails || returning || (action === syncGroup && current && !current.admission && !current.management &&
      (!current.mode || current.mode === "unavailable"))) {
    if (!result) return request("group_status");
    const details = result.status === "read" ? parseGroupDetails(parseJsonValue(result.value), caller) : null;
    if (current && details === null && result.status === "rejected") {
      return { details: { ...current.details, members: [] }, page: 0, mode: "unavailable" };
    }
    return details === null ? rejected : { details,
      page: Math.min(current?.page ?? 0, Math.max(0, Math.ceil(details.members.length / pageSize) - 1)) };
  }
  if (!current) return rejected;
  const { details, page, mode, admission, management } = current;
  if (management) {
    if (details.role === "member") return rejected;
    const next = membersAction(input, management, details, caller, request);
    return "details" in next ? { ...next, page } : next;
  }
  if (admission || action === openAdmission) {
    if (mode || details.role === "member" || (admission && action === openAdmission)) return rejected;
    const next = admissionAction(input, admission, details.role === "owner", request);
    return "entries" in next ? { ...current, admission: next } : next;
  }
  if (mode === "unavailable") return rejected;
  if (action === manageMembers && !mode && details.role !== "member" && !result)
    return { ...current, management: { page: 0 } };
  if (action === cancelEdit && mode) return { details, page };
  if (action === rename && !mode && details.role !== "member") return { ...current, mode: "rename" };
  if (action === submitName && mode === "rename" && details.role !== "member" && input.event?.value) {
    if (!result) {
      const name = input.event.value.trim();
      return displayTitle(name, 80) ? request("group_rename", { name }) : rejected;
    }
    const updated = "value" in result ? parseGroupDetails(parseJsonValue(result.value), caller) : null;
    return updated === null ? rejected : { details: updated, page: 0 };
  }
  if (!mode) {
    if (action === leave && details.role !== "owner") return { ...current, mode: "leave" };
    if (action === disband && details.role === "owner") return { ...current, mode: "disband" };
    if (action === moreMembers && details.members.length > (page + 1) * pageSize) return { details, page: page + 1 };
    if (action === previousMembers && page > 0) return { details, page: page - 1 };
  }
  if (action === confirmExit && (mode === "leave" && details.role !== "owner" ||
      mode === "disband" && details.role === "owner")) {
    const leaving = mode === "leave";
    if (!result) return request(leaving ? "group_leave" : "group_disband");
    if (result.status !== "committed") return rejected;
    const receipt = parseJsonValue(result.value);
    if (receipt && typeof receipt === "object" && !Array.isArray(receipt) &&
        receipt.status === (leaving ? "left" : "disbanded")) return { exited: true };
  }
  return rejected;
}

export function groupView(
  panel: GroupPanel, groupId: string, caller: string, fallback: string, catalogs: Record<string, GroupMessages>,
): WidgetView {
  const { details, mode, page, admission, management } = panel;
  const members = mode ? [] : details.members.slice(page * pageSize, (page + 1) * pageSize);
  const actions: (readonly [string, keyof GroupMessages])[] = mode === "unavailable"
    ? [[returnToChat, "backToConversation"]]
    : mode === "rename" ? [[cancelEdit, "cancelGroupEdit"]]
    : mode ? [[cancelEdit, "cancelGroupEdit"], [confirmExit, mode === "leave" ? "leaveGroup" : "disbandGroup"]]
    : [
        [returnToChat, "backToConversation"],
        ...(details.role === "member" ? [] : [
          [rename, "renameGroup"], [openAdmission, "groupAdmission"], [manageMembers, "manageGroupMembers"],
        ] as const),
        details.role === "owner" ? [disband, "disbandGroup"] : [leave, "leaveGroup"],
        ...(page > 0 ? [[previousMembers, "previousGroupMembers"] as const] : []),
        ...(details.members.length > (page + 1) * pageSize ? [[moreMembers, "moreGroupMembers"] as const] : []),
      ];
  const rows = (messages: GroupMessages) => mode ? [] : [
    { id: "group-id", text: messages.groupIdentifier + " · " + groupId },
    ...members.map((member, index) => ({
      id: "member-" + (page * pageSize + index),
      text: memberLabel(member, messages),
    })),
  ];
  const content = (messages: GroupMessages): Pick<WidgetView, "text" | "actions" | "input"> & {
    items: { id: string; text: string }[];
  } => management ? membersView(management, details, caller, messages) :
    admission ? admissionView(admission, details.role === "owner", details.name, messages) : {
    text: mode === "unavailable" ? messages.groupDetailsUnavailable : mode === "leave" ? messages.confirmGroupLeave :
      mode === "disband" ? messages.confirmGroupDisband : "",
    actions: actions.map(([id, label]) => ({ id, label: messages[label] })),
    items: rows(messages),
    ...(mode === "rename" ? { input: { id: submitName, label: messages.groupName, maxBytes: 80 } } : {}),
  };
  const localized = (messages: GroupMessages): WidgetLocalization => {
    const view = content(messages);
    return {
      text: view.text,
      trayLabel: messages.title,
      navigationLabel: messages.groupDetails,
      navigationEmptyText: messages.groupDetails,
      labels: {
        "dialog.title": details.name,
        ...(view.input ? { "dialog.submit": management ? view.input.label : messages.renameGroup } : {}),
        ...Object.fromEntries(view.actions.map(({ id, label }) => ["action." + id, label])),
        ...Object.fromEntries(view.items.map(({ id, text }) => ["item." + id, text])),
        ...(view.input ? { input: view.input.label } : {}),
      },
    };
  };
  const messages = catalogs[fallback]!;
  const view = content(messages);
  return {
    ...view,
    dialog: {title: details.name, closeAction: view.actions[0]!.id,
      ...(view.input ? { submitLabel: management ? view.input.label : messages.renameGroup, blocked: false } : {}) },
    ...(view.input ? { navigation: { id: "group-form", label: messages.groupDetails,
      emptyText: messages.groupDetails, selected: null, items: [] } } : {}),
    ...(!mode && !admission && !management || mode === "unavailable" ? { syncAction: syncGroup } : {}),
    ...(admission && !admission.stage ? { syncAction: syncAdmission } : {}),
    trayLabel: messages.title,
    localizations: languageAlternatives({ fallback, catalogs }, localized),
  };
}
