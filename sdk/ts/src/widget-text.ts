import type { Localization } from "./locale.js";
import { shortIdentifier } from "./validation.js";
import type { WidgetAction, WidgetActionIcon, WidgetLocalization, WidgetView } from "./widget.js";

const fixedLabels = [
  "input", "attachments.label",
  "dialog.title", "dialog.submit", "dialog.filter", "dialog.selection",
  "page.title", "page.detail", "page.notice", "page.composer-status",
] as const;
type WidgetLabel = typeof fixedLabels[number] |
  `${"action" | "entry" | "indicator" | "item" | "setting" | "status"}.${string}`;
type DirectField = Exclude<keyof WidgetLocalization, "labels">;
export type WidgetTextField = DirectField | WidgetLabel;

function direct(field: string): field is DirectField {
  return field === "text" || field === "trayLabel" || field === "navigationLabel" || field === "navigationEmptyText";
}

export function isWidgetLabel(field: string): field is WidgetLabel {
  if (fixedLabels.some(key => key === field)) return true;
  const [kind, id, suffix, extra] = field.split(".", 4);
  if (!shortIdentifier(id) || extra !== undefined) return false;
  switch (kind) {
    case "item": return suffix === undefined || suffix === "sender" || suffix === "quote-author";
    case "entry": return suffix === undefined || suffix === "detail";
    case "action": case "indicator": case "setting": case "status": return suffix === undefined;
    default: return false;
  }
}

/** Static keys cannot be used in place of a call with required arguments. */
export type MessageKey<M> = { [K in keyof M]-?: M[K] extends string ? K : never }[keyof M] & string;
export type WidgetMessage<M> = MessageKey<M> | ((messages: M) => string);
export interface WidgetText<M> {
  (field: WidgetTextField, message: WidgetMessage<M>): string;
  action(id: string, message: WidgetMessage<M>, icon?: WidgetActionIcon): WidgetAction;
  entry(id: string, message: WidgetMessage<M>): { id: string; label: string };
  item(id: string, message: WidgetMessage<M>): { id: string; text: string };
}

/** Render data and actions once. Only the selected display strings vary by
 * language. An empty override can shadow a less specific language match. */
export function localizeWidget<M>(
  catalog: Localization<M>,
  render: (text: WidgetText<M>) => Omit<WidgetView, "localizations">,
): WidgetView {
  const fields = new Map<WidgetTextField, { message: WidgetMessage<M>; base: string }>();
  let senders: Record<string, string> | undefined;
  function read(message: WidgetMessage<M>, messages: M): string {
    const value = typeof message === "function" ? message(messages) : messages[message];
    if (typeof value !== "string") throw new Error("invalid_widget_message");
    return value;
  }
  function text(field: WidgetTextField, message: WidgetMessage<M>): string {
    const known = fields.get(field);
    if (known) {
      if (known.message !== message) throw new Error("conflicting_widget_label");
      return known.base;
    }
    if (!direct(field) && !isWidgetLabel(field)) throw new Error("invalid_widget_label");
    const base = read(message, catalog.base);
    fields.set(field, { message, base });
    // A withdrawal notice displays its author only with an explicit caption.
    if (field.startsWith("item.") && field.endsWith(".sender")) (senders ??= {})[field] = base;
    return base;
  }
  const view = render(Object.assign(text, {
    action(id: string, message: WidgetMessage<M>, icon?: WidgetActionIcon) {
      const label = text(`action.${id}`, message);
      return icon ? { id, label, icon } : { id, label };
    },
    entry: (id: string, message: WidgetMessage<M>) => ({ id, label: text(`entry.${id}`, message) }),
    item: (id: string, message: WidgetMessage<M>) => ({ id, text: text(`item.${id}`, message) }),
  }));
  if (!fields.size) return view;
  const localizations = catalog.overrides(messages => {
    const override: WidgetLocalization = {};
    for (const [field, { message, base }] of fields) {
      const value = read(message, messages);
      if (value === base && senders?.[field] === undefined) continue;
      if (direct(field)) {
        override[field] = value;
      } else {
        (override.labels ??= {})[field] = value;
      }
    }
    return override;
  });
  if (senders) localizations[catalog.defaultLocale] ??= { labels: senders };
  if (!Object.keys(localizations).length) return view;
  return { ...view, localizations };
}
