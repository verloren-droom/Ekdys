/**
 * Optional first-party extension for the synthetic chat application.
 * Build with `npm --prefix sdk/ts run build:fixtures`, then select this package as EXT
 * after chat's APP argument. The build embeds the SDK helper in plugin.js.
 * The registration below matches manifest.contributions and its required chat
 * dependency. Trusted subscribe/read/invoke consent is still needed separately.
 * Returning send is a proposal to the app, not direct state mutation or I/O;
 * Rust rejects stale/revoked output and prevents recursive extension delivery.
 */
import { events } from "../../../../sdk/ts/dist/ekdys-sdk.js";

events.register({
  id: "acknowledge-message",
  topic: "message",
  handle: () => ({ action: "send", value: "已收到合成消息" }),
});
