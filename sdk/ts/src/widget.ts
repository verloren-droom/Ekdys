/** Declarative plugin widgets. The SDK validates snapshots, the CLI authorizes
 * actions, and the graphical client renders accepted views. */
import { isDeviceOperation, type Capability, type DeviceOperation } from "./manifest.js";
import { MAX_WIDGET_ATTACHMENT_COUNT } from "./attachment.js";
import { parseJsonValue, type JsonValue } from "./json.js";
import { MAX_HTTPS_ARGUMENT_BYTES, MAX_PLUGIN_INPUT_BYTES, boundedText, displayTitle, hasExactFields, shortIdentifier, utf8Bytes } from "./validation.js";
import { isLocaleTag } from "./locale.js";
import { isWidgetLabel } from "./widget-text.js";

export const WIDGET_VERSION = 1 as const;
export const MAX_WIDGET_ITEMS = 12;
export const MAX_WIDGET_LIST_VIEW_BYTES = 15 * 1024;
type ActionLabel = { id: string; label: string };
export type WidgetAttachments = { pageTransfer?: boolean; send: string; read: string; label: string; maxBytes: number | null; maxCount: number; formats: string[] };
const actionIcons = ["add", "personAdd", "groupAdd", "inbox", "refresh", "more", "search", "history", "latest", "bell", "bellOff", "terminal", "tune", "key", "globe"] as const;
export type WidgetActionIcon = typeof actionIcons[number];
export type WidgetAction = ActionLabel & { device?: Exclude<DeviceOperation, "client.https.request">; https?: string; icon?: WidgetActionIcon; destructive?: true };
export type WidgetTextInput = { id: string; label: string; maxBytes: number; https?: string; suggestions?: {label: string; value: string}[] };
export type WidgetQuote = { id: string; author: string; text?: string };
type TextRange = { start: number; end: number };
export type WidgetQuoteSelection = { id: string; range?: TextRange };
type ConversationMessage = { side: "incoming" | "outgoing"; sender?: string; senderId?: string; time?: string };
export type WidgetListItem = { id: string } & (
  | ConversationMessage & (
      | { text: string; attachmentBytes?: number; attachmentSha256?: string; attachmentName?: string; emphasized?: true; highlights?: TextRange[]; menuAction?: ActionLabel; quoteAction?: string; canQuote?: true; quote?: WidgetQuote }
      | { text: null; attachmentBytes?: never; attachmentSha256?: never; attachmentName?: never; canQuote?: never; quote?: never }
    )
  | { text: string; side?: never; attachmentBytes?: never; attachmentSha256?: never; attachmentName?: never; sender?: never; senderId?: never; time?: never; canQuote?: never; quote?: never }
);
export type WidgetNavigation = {
  id: string;
  label: string;
  emptyText: string;
  selected: string | null;
  items: { id: string; label: string; detail?: string; accountId?: string; lastMessageAt?: number; unreadCount?: number; indicator?: { icon: WidgetActionIcon; label: string }; group?: true }[];
  toolbarActions?: string[];
  headerActions?: string[];
  entryActions?: { id: string; label: string; items: string[]; destructive?: true }[];
  recentFirst?: true;
  pinned?: string[];
};
const statusIcons = ["people", "inbox", "sync", "upload", "download"] as const;
export type WidgetStatusIcon = typeof statusIcons[number];
export type WidgetStatusItem = {
  id: string;
  label: string;
  icon?: WidgetStatusIcon;
  count?: number;
  action?: string;
};
export type WidgetBadge = { count?: number };
export type WidgetSetting = { id: string; label: string; enabled: boolean };
export type WidgetDialog = {
  title: string;
  closeAction: string;
} & (
  | { submitLabel: string; blocked: boolean; picker?: { filterLabel: string; selectionLabel: string; selected: string[] }; tabs?: never; menu?: never }
  | { submitLabel?: never; blocked?: never; picker?: never; tabs?: { actions: string[]; selected: string }; menu?: true }
);
export type WidgetLocalization = {
  text?: string;
  trayLabel?: string;
  navigationLabel?: string;
  navigationEmptyText?: string;
  labels?: Record<string, string>;
};
export type WidgetView = {
  text: string;
  actions: WidgetAction[];
  page?: { type: "compose" | "form" | "menu"; title: string; detail?: string; notice?: string;
    headerAction?: string; backAction?: string; composerAction?: string; selectedAction?: string;
    composerStatus?: { label: string; progress?: number } };
  layout?: "conversation";
  input?: WidgetTextInput;
  items?: WidgetListItem[];
  attachments?: WidgetAttachments;
  navigation?: WidgetNavigation;
  trayLabel?: string;
  statusItems?: WidgetStatusItem[];
  badge?: WidgetBadge;
  settings?: WidgetSetting[];
  localizations?: Record<string, WidgetLocalization>;
  dialog?: WidgetDialog;
  syncAction?: string;
  notificationAction?: string;
  shortcutActions?: string[];
};
export type WidgetSnapshot = {
  widgetVersion: 1;
  state: JsonValue;
  view: WidgetView;
};
export type DeviceResult =
  | { status: "denied" | "unavailable" | "cancelled" | "timeout" | "failed" | "unknown" }
  | { status: "failed"; code: string }
  | { status: "ok"; jpeg: string }
  | { status: "ok"; pcm: string }
  | { status: "ok"; nearby: boolean }
  | { status: "ok"; text: string | null }
  | { status: "ok"; latitudeTenths: number; longitudeTenths: number }
  | { status: "ok" };
export type WidgetInput = {
  /** This plugin's current client grants for rendering. The host checks each operation. */
  readonly granted: readonly Extract<Capability, `client.${string}`>[];
  widgetVersion: 1;
  state: JsonValue;
  account?: { id: string; requestId: string; matchStagingReceipt?: true; readAttachmentPart?: true };
  accountResult?:
    | { status: "read" | "committed"; value: string }
    | { status: "denied" | "rejected" };
  event: null | ({ action: string; deviceResult?: DeviceResult } & (
    | { value?: string; quote?: never }
    | { value: string; quote: WidgetQuoteSelection }
  ));
};
export type WidgetHandler = (input: WidgetInput) => {
  capability: "host.echo";
  payload: WidgetSnapshot | { accountRequest: string; stagingReceipt?: string; readPart?: number } | { attachmentPart: string } | { attachmentStaged: true } | { actionRejected: true | "file_transfer_too_large" };
};

export class WidgetValidationError extends Error {
  readonly code = "invalid_widget";

  constructor() {
    super("invalid_widget");
    this.name = "WidgetValidationError";
  }
}

function invalid(): never {
  throw new WidgetValidationError();
}

function object(value: JsonValue, fields: readonly string[]): Record<string, JsonValue> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) invalid();
  if (!hasExactFields(value, fields)) invalid();
  return value;
}

/** Validate untrusted snapshot text; this neither renders nor authorizes actions. */
export function parseWidgetSnapshot(source: string): WidgetSnapshot {
  let value: JsonValue;
  try {
    value = parseJsonValue(source);
  } catch {
    invalid();
  }
  const snapshot = object(value, ["widgetVersion", "state", "view"]);
  if (snapshot.widgetVersion !== WIDGET_VERSION) invalid();
  const rawView = snapshot.view!;
  const has = (field: string) => rawView !== null && typeof rawView === "object" && Object.hasOwn(rawView, field);
  const optionalFields = ["input", "items", "navigation", "trayLabel", "statusItems", "badge", "settings", "localizations", "page", "layout", "dialog", "syncAction", "notificationAction", "shortcutActions", "attachments"].filter(has);
  const view = object(rawView, ["text", "actions", ...optionalFields]);
  const conversation = view.layout === "conversation";
  if (has("layout") && (!conversation || !has("navigation"))) invalid();
  if (has("trayLabel") && !displayTitle(view.trayLabel)) invalid();
  if (has("localizations")) {
    const raw = view.localizations;
    if (raw === null || typeof raw !== "object" || Array.isArray(raw)) invalid();
    for (const [language, value] of Object.entries(raw)) {
      if (!isLocaleTag(language)) invalid();
      const fields = ["text", "trayLabel", "navigationLabel", "navigationEmptyText", "labels"]
        .filter(field => value !== null && typeof value === "object" && Object.hasOwn(value, field));
      const labels = object(value, fields);
      if (fields.some(field => field !== "labels" && !displayTitle(labels[field]) &&
          (field !== "text" || labels.text !== ""))) invalid();
      if (fields.includes("labels")) {
        const overrides = labels.labels;
        if (overrides === null || typeof overrides !== "object" || Array.isArray(overrides) ||
            Object.entries(overrides).some(([key, label]) =>
              !isWidgetLabel(key) || !displayTitle(label))) invalid();
      }
    }
  }
  if (!Array.isArray(view.actions) || view.actions.length > 10) invalid();
  const seen = new Set<string>();
  for (const raw of view.actions) {
    const optional = ["device", "https", "icon", "destructive"].filter(key => raw !== null && typeof raw === "object" && Object.hasOwn(raw, key));
    const action = object(raw, ["id", "label", ...optional]);
    if (optional.includes("device") && (!isDeviceOperation(action.device) || action.device === "client.https.request")) invalid();
    if (optional.includes("https") && (optional.includes("device") || !boundedText(action.https, MAX_HTTPS_ARGUMENT_BYTES, true))) invalid();
    if (optional.includes("icon") && !actionIcons.some(icon => icon === action.icon)) invalid();
    if (optional.includes("destructive") && action.destructive !== true) invalid();
    if (!shortIdentifier(action.id)) invalid();
    if (seen.has(action.id) || !displayTitle(action.label)) invalid();
    seen.add(action.id);
  }
  let compose = false;
  if (has("page")) {
    if (["layout","dialog","navigation","settings"].some(has)) invalid();
    const raw = view.page!;
    const extra = ["detail","notice","headerAction","backAction","composerAction","selectedAction","composerStatus"]
      .filter(k => raw !== null && typeof raw === "object" && Object.hasOwn(raw,k));
    const page = object(raw,["type","title",...extra]);
    if ((page.type !== "compose" && page.type !== "form" && page.type !== "menu") || !displayTitle(page.title)) invalid();
    compose = page.type === "compose";
    const menu = page.type === "menu";
    for (const k of ["detail","notice"]) if (extra.includes(k) && !displayTitle(page[k])) invalid();
    const references = ["headerAction","backAction","composerAction","selectedAction"]
      .filter(k => extra.includes(k)).map(k => page[k]);
    if (references.some(value => typeof value !== "string" || !seen.has(value)) ||
        new Set(references).size !== references.length ||
        (extra.includes("composerAction") && (!compose || !has("input"))) ||
        (menu && (!extra.includes("backAction") || has("input"))) ||
        (!menu && extra.includes("selectedAction"))) invalid();
    if (extra.includes("composerStatus")) {
      if (!extra.includes("composerAction")) invalid();
      const rawStatus = page.composerStatus!;
      const progress = rawStatus !== null && typeof rawStatus === "object" && Object.hasOwn(rawStatus, "progress");
      const status = object(rawStatus, progress ? ["label", "progress"] : ["label"]);
      if (!displayTitle(status.label) ||
          (progress && (typeof status.progress !== "number" || !Number.isInteger(status.progress) ||
            status.progress < 0 || status.progress > 10000))) invalid();
    }
  }
  const body = compose && typeof view.text === "string" ? view.text.replace(/[\n\t]/gu," ") : view.text;
  if (!boundedText(body, 4096)) invalid();
  let inputId: string | undefined;
  if (has("input")) {
    const raw = view.input!;
    const suggested = raw !== null && typeof raw === "object" && Object.hasOwn(raw, "suggestions");
    const https = raw !== null && typeof raw === "object" && Object.hasOwn(raw, "https");
    const input = object(raw, ["id", "label", "maxBytes", ...(suggested ? ["suggestions"] : []), ...(https ? ["https"] : [])]);
    if (https && !boundedText(input.https, MAX_HTTPS_ARGUMENT_BYTES, true)) invalid();
    if (suggested) {
      if (!Array.isArray(input.suggestions) || input.suggestions.length > 16) invalid();
      const values = new Set<string>();
      for (const raw of input.suggestions) {
        const option = object(raw, ["label", "value"]);
        if (!displayTitle(option.label) || typeof option.value !== "string" ||
            !displayTitle(option.value) || utf8Bytes(option.value) > 64 || values.has(option.value)) invalid();
        values.add(option.value);
      }
    }
    if (!shortIdentifier(input.id) || seen.has(input.id) || !displayTitle(input.label) ||
        typeof input.maxBytes !== "number" || !Number.isInteger(input.maxBytes) ||
        input.maxBytes < 1 || input.maxBytes > MAX_PLUGIN_INPUT_BYTES) invalid();
    inputId = input.id;
  }
  const menuIds = new Set<string>();
  const quoteIds = new Set<string>();
  const rawAttachments = view.attachments;
  const pageTransfer = rawAttachments !== null && typeof rawAttachments === "object" && Object.hasOwn(rawAttachments, "pageTransfer");
  const attachments = has("attachments") ? object(view.attachments!, ["send", "read", "label", "maxBytes", "maxCount", "formats", ...(pageTransfer ? ["pageTransfer"] : [])]) : undefined;
  if (attachments !== undefined && (!conversation || inputId === undefined || (pageTransfer && typeof attachments.pageTransfer !== "boolean") ||
      !shortIdentifier(attachments.send) || !shortIdentifier(attachments.read) || attachments.send === attachments.read ||
      [attachments.send, attachments.read].some(id => seen.has(id) || id === inputId) ||
      !displayTitle(attachments.label) || !Array.isArray(attachments.formats) || attachments.formats.length > 8 ||
      attachments.formats.some(value => typeof value !== "string" || !/^[a-z0-9]{1,8}$/u.test(value)) ||
      new Set(attachments.formats).size !== attachments.formats.length ||
      typeof attachments.maxCount !== "number" || !Number.isInteger(attachments.maxCount) ||
      attachments.maxCount < 1 || attachments.maxCount > MAX_WIDGET_ATTACHMENT_COUNT ||
      (attachments.maxBytes !== null && (typeof attachments.maxBytes !== "number" ||
        !Number.isSafeInteger(attachments.maxBytes) || attachments.maxBytes < 1)))) invalid();
  const isItemAction = (id: string) => menuIds.has(id) || quoteIds.has(id) || id === attachments?.send || id === attachments?.read;
  if (has("items")) {
    if (!Array.isArray(view.items) || view.items.length > MAX_WIDGET_ITEMS) invalid();
    const ids = new Set<string>();
    const withdrawn = new Set<string>();
    const quotedWithText: string[] = [];
    for (const raw of view.items) {
      const fields = ["sender", "senderId", "time", "canQuote", "quote", "emphasized", "highlights", "menuAction", "quoteAction", "attachmentBytes", "attachmentSha256", "attachmentName"].filter(field =>
        raw !== null && typeof raw === "object" && Object.hasOwn(raw, field));
      const item = object(raw, conversation ? ["id", "text", "side", ...fields] : ["id", "text"]);
      if (!shortIdentifier(item.id) || ids.has(item.id)) invalid();
      if (item.text === null && conversation) {
        if (fields.includes("canQuote") || fields.includes("quote")) invalid();
        withdrawn.add(item.id);
      } else if (!boundedText(item.text, conversation ? 1024 : 512, true) || /[\u2028\u2029]/u.test(item.text)) invalid();
      if (conversation && ((item.side !== "incoming" && item.side !== "outgoing") ||
          ["sender", "time"].some(field => Object.hasOwn(item, field) && !displayTitle(item[field])))) invalid();
      if (fields.includes("senderId") && (!fields.includes("sender") ||
          typeof item.senderId !== "string" || !displayTitle(item.senderId) || utf8Bytes(item.senderId) > 64)) invalid();
      if (fields.includes("attachmentBytes") !== fields.includes("attachmentSha256")) invalid();
      if (fields.includes("attachmentName") && (!fields.includes("attachmentBytes") ||
          !displayTitle(item.attachmentName, 64) || typeof item.attachmentName !== "string" ||
          item.attachmentName.startsWith(".") || item.attachmentName !== item.attachmentName.trim() ||
          /[\\/:*?"<>|\p{Cf}]/u.test(item.attachmentName))) invalid();
      if (fields.includes("attachmentBytes") && (attachments === undefined || item.text === null ||
          typeof item.attachmentBytes !== "number" || !Number.isSafeInteger(item.attachmentBytes) || item.attachmentBytes < 1 ||
          typeof item.attachmentSha256 !== "string" || !/^[a-f0-9]{64}$/u.test(item.attachmentSha256))) invalid();
      if (fields.includes("menuAction")) {
        const action = object(item.menuAction!, ["id", "label"]);
        if (!conversation || item.text === null || !shortIdentifier(action.id) || !displayTitle(action.label) ||
            seen.has(action.id) || action.id === inputId || quoteIds.has(action.id) ||
            action.id === attachments?.send || action.id === attachments?.read) invalid();
        menuIds.add(action.id);
      }
      if (fields.includes("quoteAction")) {
        if (!fields.includes("quote") || !shortIdentifier(item.quoteAction) ||
            seen.has(item.quoteAction) || item.quoteAction === inputId || menuIds.has(item.quoteAction) ||
            item.quoteAction === attachments?.send || item.quoteAction === attachments?.read) invalid();
        quoteIds.add(item.quoteAction);
      }
      if (fields.includes("emphasized") && (item.emphasized!==true || item.text===null)) invalid();
      if (fields.includes("highlights")) {
        const ranges = item.highlights;
        if (typeof item.text !== "string" || !Array.isArray(ranges) || ranges.length < 1 || ranges.length > 16) invalid();
        const length = Array.from(item.text).length;
        let previous = 0;
        for (const value of ranges) {
          const { start, end } = object(value, ["start", "end"]);
          if (typeof start !== "number" || typeof end !== "number" ||
              !Number.isSafeInteger(start) || !Number.isSafeInteger(end) ||
              start < previous || end <= start || end > length) invalid();
          previous = end;
        }
      }
      if (fields.includes("canQuote") && (item.canQuote !== true || inputId === undefined)) invalid();
      if (fields.includes("quote")) {
        const raw = item.quote!;
        const hasText = raw !== null && typeof raw === "object" && Object.hasOwn(raw, "text");
        const quote = object(raw, hasText ? ["id", "author", "text"] : ["id", "author"]);
        if (!shortIdentifier(quote.id) || quote.id === item.id || !displayTitle(quote.author) ||
            (hasText && (!boundedText(quote.text, 96, true) || /[\u2028\u2029]/u.test(quote.text)))) invalid();
        if (hasText) quotedWithText.push(quote.id);
      }
      ids.add(item.id);
    }
    if (quotedWithText.some(id => withdrawn.has(id))) invalid();
  }
  let navigationId: string | undefined;
  const entryActionIds = new Set<string>();
  let navigationIds: Set<string> | undefined;
  let hasSelection = false;
  if (has("navigation")) {
    const raw = view.navigation!;
    const optional = ["toolbarActions", "headerActions", "entryActions", "recentFirst", "pinned"].filter(key =>
      raw !== null && typeof raw === "object" && Object.hasOwn(raw, key));
    const navigation = object(raw, ["id", "label", "emptyText", "selected", "items", ...optional]);
    if (attachments !== undefined && navigation.selected === null) invalid();
    if (!shortIdentifier(navigation.id) || seen.has(navigation.id) || isItemAction(navigation.id) || inputId === navigation.id ||
        !displayTitle(navigation.label) || !displayTitle(navigation.emptyText) ||
        !Array.isArray(navigation.items) || navigation.items.length > 32) invalid();
    const toolbarActions = navigation.toolbarActions;
    if (optional.includes("toolbarActions") && (!conversation || !Array.isArray(toolbarActions) ||
        toolbarActions.length > seen.size || new Set(toolbarActions).size !== toolbarActions.length ||
        toolbarActions.some(id => typeof id !== "string" || !seen.has(id)))) invalid();
    const headerActions = navigation.headerActions;
    if (optional.includes("headerActions") &&
        (!conversation || !Array.isArray(headerActions) || headerActions.length < 1 || headerActions.length > 3 ||
          new Set(headerActions).size !== headerActions.length || headerActions.some(id =>
            typeof id !== "string" || !seen.has(id) || (Array.isArray(toolbarActions) && toolbarActions.includes(id))))) invalid();
    const ids = new Set<string>();
    for (const raw of navigation.items) {
      const optional = ["detail", "accountId", "lastMessageAt", "unreadCount", "indicator", "group"].filter(key =>
        raw !== null && typeof raw === "object" && Object.hasOwn(raw, key));
      const item = object(raw, ["id", "label", ...optional]);
      if (optional.includes("indicator")) {
        const indicator = object(item.indicator!, ["icon", "label"]);
        if (!conversation || !actionIcons.some(icon => icon === indicator.icon) || !displayTitle(indicator.label)) invalid();
      }
      if (!shortIdentifier(item.id) || ids.has(item.id) || !displayTitle(item.label) ||
          (optional.includes("detail") &&
            (!boundedText(item.detail, 128, true) || /[\u2028\u2029]/u.test(item.detail))) ||
          (optional.includes("accountId") && (typeof item.accountId !== "string" ||
            !/^user:(?!0{32}$)[a-f0-9]{32}$/u.test(item.accountId) || item.group === true)) ||
          (optional.includes("lastMessageAt") && (!conversation || !validTimestamp(item.lastMessageAt))) ||
          (optional.includes("unreadCount") && (!conversation || !validCount(item.unreadCount))) ||
          (optional.includes("group") && ((!conversation && !has("dialog")) || item.group !== true))) invalid();
      ids.add(item.id);
    }
    const validTargets = (targets: unknown) =>
      Array.isArray(targets) && targets.length > 0 && targets.length <= ids.size &&
      new Set(targets).size === targets.length &&
      targets.every(id => typeof id === "string" && ids.has(id));
    if (optional.includes("recentFirst") && (!conversation || navigation.recentFirst !== true)) invalid();
    if (optional.includes("pinned") &&
        (navigation.recentFirst !== true || !validTargets(navigation.pinned))) invalid();
    if (optional.includes("entryActions")) {
      const actions = navigation.entryActions;
      const dialog = view.dialog;
      const dialogList = dialog !== null &&
        typeof dialog === "object" && !Array.isArray(dialog) && !Object.hasOwn(dialog, "picker");
      if ((!conversation && !dialogList) || !Array.isArray(actions) ||
          actions.length < 1 || actions.length > (conversation ? 3 : 6)) invalid();
      for (const raw of actions) {
        const destructive = raw !== null && typeof raw === "object" && Object.hasOwn(raw, "destructive");
        const action = object(raw, ["id", "label", "items", ...(destructive ? ["destructive"] : [])]);
        if (!shortIdentifier(action.id) || !displayTitle(action.label) ||
            action.id === navigation.id || action.id === inputId || seen.has(action.id) ||
            isItemAction(action.id) || entryActionIds.has(action.id) || !validTargets(action.items) ||
            (destructive && action.destructive !== true)) invalid();
        entryActionIds.add(action.id);
      }
    }
    if (navigation.selected !== null && (typeof navigation.selected !== "string" || !ids.has(navigation.selected))) invalid();
    if (conversation && Array.isArray(view.items) && view.items.length > 0 && navigation.selected === null) invalid();
    navigationId = navigation.id;
    navigationIds = ids;
    hasSelection = navigation.selected !== null;
  }
  if (has("dialog")) {
    const raw = view.dialog!;
    const optional = ["submitLabel", "blocked", "picker", "tabs", "menu"].filter(key =>
      raw !== null && typeof raw === "object" && Object.hasOwn(raw, key));
    const dialog = object(raw, ["title", "closeAction", ...optional]);
    const form = inputId !== undefined;
    const picker = optional.includes("picker");
    const tabs = optional.includes("tabs");
    const menu = optional.includes("menu");
    if (conversation || !displayTitle(dialog.title) || typeof dialog.closeAction !== "string" ||
        !seen.has(dialog.closeAction)) invalid();
    if (form ? navigationId === undefined || !displayTitle(dialog.submitLabel) ||
        typeof dialog.blocked !== "boolean" || tabs || menu || (!picker && navigationIds!.size > 8) :
        optional.some(key => key !== "tabs" && key !== "menu")) invalid();
    if (menu && (dialog.menu !== true || tabs || navigationId !== undefined)) invalid();
    if (picker) {
      const { filterLabel, selectionLabel, selected } = object(dialog.picker!, ["filterLabel", "selectionLabel", "selected"]);
      if (!displayTitle(filterLabel) || !displayTitle(selectionLabel) || hasSelection ||
          (Array.isArray(view.items) && view.items.length > 0) ||
          !Array.isArray(selected) || selected.length > navigationIds!.size || new Set(selected).size !== selected.length ||
          selected.some(id => typeof id !== "string" || !navigationIds!.has(id))) invalid();
    }
    if (tabs) {
      const { actions, selected } = object(dialog.tabs!, ["actions", "selected"]);
      if (!Array.isArray(actions) || actions.length < 2 || actions.length > 4 ||
          new Set(actions).size !== actions.length || typeof selected !== "string" || !actions.includes(selected) ||
          actions.some(id => typeof id !== "string" || id === dialog.closeAction || !seen.has(id))) invalid();
    }
  }
  if (has("syncAction") &&
      (!shortIdentifier(view.syncAction) || seen.has(view.syncAction) || view.syncAction === inputId ||
       view.syncAction === navigationId || isItemAction(view.syncAction) || entryActionIds.has(view.syncAction))) invalid();
  if ((has("navigation") || Array.isArray(view.items) && view.items.length > 0) &&
      utf8Bytes(JSON.stringify(view)) > MAX_WIDGET_LIST_VIEW_BYTES) invalid();
  if (has("statusItems")) {
    if (!Array.isArray(view.statusItems) || view.statusItems.length > 4) invalid();
    const ids = new Set<string>();
    for (const raw of view.statusItems) {
      const optional = ["action", "icon", "count"].filter(key =>
        raw !== null && typeof raw === "object" && Object.hasOwn(raw, key));
      const item = object(raw, ["id", "label", ...optional]);
      if (!shortIdentifier(item.id) || ids.has(item.id) || !displayTitle(item.label) ||
          (optional.includes("action") && (typeof item.action !== "string" || !seen.has(item.action))) ||
          (optional.includes("icon") && !statusIcons.some(icon => icon === item.icon)) ||
          (optional.includes("count") && (!optional.includes("icon") || !validCount(item.count)))) invalid();
      ids.add(item.id);
    }
  }
  if (has("badge")) {
    const raw = view.badge;
    const hasCount = raw !== null && typeof raw === "object" && Object.hasOwn(raw, "count");
    const badge = object(raw!, hasCount ? ["count"] : []);
    if (hasCount && !validCount(badge.count)) invalid();
  }
  if (has("settings")) {
    if (!Array.isArray(view.settings) || view.settings.length > 8) invalid();
    const ids = new Set<string>();
    for (const raw of view.settings) {
      const setting = object(raw, ["id", "label", "enabled"]);
      if (!shortIdentifier(setting.id) || ids.has(setting.id) || seen.has(setting.id) ||
          setting.id === view.syncAction || setting.id === inputId || setting.id === navigationId || isItemAction(setting.id) || entryActionIds.has(setting.id) ||
          !displayTitle(setting.label) || typeof setting.enabled !== "boolean") invalid();
      ids.add(setting.id);
    }
  }
  if (has("shortcutActions")) {
    const ids = view.shortcutActions;
    if (!Array.isArray(ids) || ids.length < 1 || ids.length > 4 || new Set(ids).size !== ids.length ||
        ids.some(id => typeof id !== "string" || !seen.has(id) || id === view.notificationAction)) invalid();
  }
  if (has("notificationAction")) {
    const id = view.notificationAction;
    const navigation = view.navigation as WidgetNavigation | undefined;
    if (!conversation || !has("syncAction") || !shortIdentifier(id) ||
        !(view.actions as WidgetAction[]).some(action => action.id === id && action.device === "client.notification.show") ||
        navigation?.headerActions?.includes(id) || navigation?.toolbarActions?.includes(id) ||
        (view.statusItems as WidgetStatusItem[] | undefined)?.some(item => item.action === id)) invalid();
  }
  return value as WidgetSnapshot;
}

function validCount(value: unknown): boolean {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= 999999;
}

function validTimestamp(value: unknown): boolean {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 && value <= 8640000000000000;
}
