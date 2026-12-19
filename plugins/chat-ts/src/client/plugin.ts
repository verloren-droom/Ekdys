import type { WidgetHandler } from "@ekdys/plugin-sdk";
import { connected, navigationCount } from "./connected.js";
import { social } from "./social.js";
import { offline } from "./social-view.js";

const handle: WidgetHandler = input => {
  if (input.widgetVersion !== 1) throw new Error("invalid_chat_widget_event");
  const disconnected = input.accountResult?.status === "denied";
  const payload = disconnected ? offline({ ...input, state: null, event: null }) :
    input.account === undefined ? offline(input) :
    social(input) ?? connected(input);
  if ("view" in payload) {
    const count = navigationCount(payload.state);
    if (count > 0) payload.view.badge = { count };
  }
  return { capability: "host.echo", payload };
};
Object.assign(globalThis, { handle });
