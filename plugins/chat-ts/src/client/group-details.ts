import { MAX_GROUP_NAME_BYTES } from "../shared/limits.js";
import { i18n, type Messages } from "./i18n/messages.js";
import { isDisplayTitle, parseJsonValue, widgets, type WidgetInput, type WidgetText, type WidgetView } from "@ekdys/plugin-sdk";

import { admissionAction, admissionView, openAdmission, syncAdmission, type AdmissionPanel } from "./group-admission.js";
import { backToGroup, manageMembers, memberLabel, membersAction, membersView, parseGroupDetails,
  type GroupDetails, type GroupRequest, type MembersPanel } from "./group-members.js";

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
      return isDisplayTitle(name, MAX_GROUP_NAME_BYTES) ? request("group_rename", { name }) : rejected;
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

function groupContent(
  panel: GroupPanel, groupId: string, caller: string, text: WidgetText<Messages>,
): Pick<WidgetView, "text" | "actions" | "items" | "input" | "syncAction"> {
  const { details, mode, page, admission, management } = panel;
  if (management) return membersView(management, details, caller, text);
  if (admission) return {
    ...admissionView(admission, details.role === "owner", details.name, text),
    ...(!admission.stage ? { syncAction: syncAdmission } : {}),
  };
  const { action, item } = text;
  if (mode === "unavailable") return {
    text: text("text", "groupDetailsUnavailable"), actions: [action(returnToChat, "backToConversation")],
    items: [], syncAction: syncGroup,
  };
  if (mode) {
    const cancel = action(cancelEdit, "cancelGroupEdit");
    if (mode === "rename") return {
      text: "", actions: [cancel], items: [],
      input: { id: submitName, label: text("input", "groupName"), maxBytes: MAX_GROUP_NAME_BYTES },
    };
    return {
      text: text("text", mode === "leave" ? "confirmGroupLeave" : "confirmGroupDisband"),
      actions: [cancel, action(confirmExit, mode === "leave" ? "leaveGroup" : "disbandGroup")], items: [],
    };
  }
  const offset = page * pageSize;
  const actions = [action(returnToChat, "backToConversation")];
  if (details.role !== "member") actions.push(
    action(rename, "renameGroup"), action(openAdmission, "groupAdmission"), action(manageMembers, "manageGroupMembers"),
  );
  actions.push(details.role === "owner" ? action(disband, "disbandGroup") : action(leave, "leaveGroup"));
  if (page > 0) actions.push(action(previousMembers, "previousGroupMembers"));
  if (offset + pageSize < details.members.length) actions.push(action(moreMembers, "moreGroupMembers"));
  return {
    text: "", actions, syncAction: syncGroup,
    items: [
      item("group-id", m => m.groupIdentifier + " · " + groupId),
      ...details.members.slice(offset, offset + pageSize).map((member, index) =>
        item("member-" + (offset + index), m => memberLabel(member, m))),
    ],
  };
}

export function groupView(panel: GroupPanel, groupId: string, caller: string): WidgetView {
  return widgets.localize(i18n, text => {
    const view = groupContent(panel, groupId, caller, text);
    const dialog = { title: panel.details.name, closeAction: view.actions[0]!.id };
    return {
      ...view,
      trayLabel: text("trayLabel", "title"),
      dialog: view.input ? {
        ...dialog, submitLabel: text("dialog.submit", panel.management ? "findUser" : "renameGroup"), blocked: false,
      } : dialog,
      ...(view.input ? { navigation: {
        id: "group-form", label: text("navigationLabel", "groupDetails"),
        emptyText: text("navigationEmptyText", "groupDetails"), selected: null, items: [],
      } } : {}),
    };
  });
}
