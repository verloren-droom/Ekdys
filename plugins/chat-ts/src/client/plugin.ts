import type { WidgetHandler } from "../../../../sdk/ts/dist/ekdys-sdk.js";
import { connected, navigationCount, previewConversation } from "./connected.js";
import { offline, social, type Messages } from "./social.js";

declare const EKDYS_LANGUAGES: { fallback: string; catalogs: Record<string, Messages> };
declare const EKDYS_PREVIEW: boolean;
const { fallback, catalogs } = EKDYS_LANGUAGES;

const handle: WidgetHandler = input => {
  if (input.widgetVersion !== 1) throw new Error("invalid_chat_widget_event");
  const disconnected = input.accountResult?.status === "denied";
  const payload = EKDYS_PREVIEW ? previewConversation(input, fallback, catalogs) :
    disconnected ? offline({ ...input, state: null, event: null }, fallback, catalogs) :
    input.account === undefined ? offline(input, fallback, catalogs) :
    social(input, fallback, catalogs) ?? connected(input, fallback, catalogs);
  if ("view" in payload) {
    const count = navigationCount(payload.state);
    if (count > 0) payload.view.badge = { count };
  }
  return { capability: "host.echo", payload };
};
Object.assign(globalThis, { handle });
