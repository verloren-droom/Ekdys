import { languageMessages, type LanguageTable } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { wordListLimits } from "./moderation.js";

const administration = {
  account_list: null,
  group_list: null,
  term_list: null,
  window_status: null,
  attachment_rules: null,
  set_formats: "allowedFormats",
  set_max_count: "allowedCount",
  word_add: "term",
  word_remove: "term",
  mute: "accountId",
  retract_window: "minutes",
  group_status: "groupId",
  group_disband: "groupId",
} as const;

type Operation = keyof typeof administration;
type Field = Exclude<(typeof administration)[Operation], null>;
const sections = [
  ["people", ["account_list"], ["mute"]],
  ["groups", ["group_list"], ["group_status", "group_disband"]],
  ["filter", ["term_list", "word_add"], ["word_remove"]],
  ["timer", ["window_status", "retract_window"], []],
  ["attachments", ["attachment_rules", "set_formats", "set_max_count"], []],
] as const;
const labels = ["status", "name", "members", "role", "id", "active", "missing",
  "disbanded", "owner", "admin", "member"] as const;
type Messages = Record<Operation | Field | typeof sections[number][0] | typeof labels[number] |
  "serviceTitle" | "serviceInput" | "adminTitle" | "mutedAccount" |
  "searchAccounts" | "searchGroups" | "unmute", string>;

declare const EKDYS_LANGUAGES: LanguageTable<Messages>;

export function language(locale?: string): Messages {
  return languageMessages(EKDYS_LANGUAGES, locale);
}

export function adminView(locale: string) {
  const messages = language(locale);
  return {
    title: messages.adminTitle,
    sections: sections.map(([icon, actions, rows]) => ({ label: messages[icon], icon, actions: [...actions], rows: [...rows] })),
    labels: Object.fromEntries(labels.map(key => [key, messages[key]])),

    operations: (Object.keys(administration) as Operation[]).map(id => {
      const field = administration[id];
      return {
        id, label: messages[id],
        ...(["group_disband", "word_remove"].includes(id) ? { confirm: true } : {}),
        ...(field === null ? {} : { field: messages[field] }),
        ...(id === "word_add" ? { wordList: wordListLimits } : {}),
        ...(id === "account_list" ? {
          search: { label: messages.searchAccounts },
          rowStatus: { read: "mute_states", label: messages.mutedAccount },
        } : {}),
        ...(id === "group_list" ? {
          search: { label: messages.searchGroups, keyPrefix: "group:" },
        } : {}),
        ...(id === "mute" ? { icon: "volumeOff", toggleOff: { id: "unmute", label: messages.unmute, icon: "volumeOn" } } : {}),
        ...(id === "group_status" ? { detail: true } : {}),
        ...(id === "retract_window" ? { setting: "retractMinutes" } : {}),
        ...(id === "set_formats" ? { setting: "formats" } : {}),
        ...(id === "set_max_count" ? { setting: "maxCount" } : {}),
      };
    }),
  };
}
