import { widgets } from "@ekdys/plugin-sdk";
import { connected, navigationCount } from "./connected.js";
import { social } from "./social.js";
import { offline } from "./social-view.js";

widgets.register(input => {
  const disconnected = input.accountResult?.status === "denied";
  const payload = disconnected ? offline({ ...input, state: null, event: null }) :
    input.account === undefined ? offline(input) :
    social(input) ?? connected(input);
  if ("view" in payload) {
    const count = navigationCount(payload.state);
    if (count > 0) payload.view.badge = { count };
  }
  return payload;
});
