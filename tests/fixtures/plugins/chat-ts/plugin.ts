/**
 * First-party in-memory chat application used to exercise the public AppHandler.
 * Build with `npm --prefix sdk/ts run build:fixtures`, then select this package as APP in
 * the server's --serve arguments; it is not an echo/status CLI probe.
 * State arrives from Rust on each call, including initialization with no event.
 * The last 16 synthetic messages and their view stay in memory; these events
 * provide neither durable delivery nor a production room/member policy.
 */
import { plugins, type AppHandler, type AppOutput } from "../../../../sdk/ts/dist/ekdys-sdk.js";

const chat: AppHandler = input => {
  type Message = { id: string; text: string };
  let messages: Message[] = [];
  const events: AppOutput["events"] = [];
  if (input.eventVersion !== 1) throw new Error("invalid_chat_input");
  if (input.state !== null) {
    const state = input.state as { messages?: Message[] };
    if (!Array.isArray(state.messages) || state.messages.length > 16) throw new Error("invalid_chat_state");
    messages = state.messages;
  }
  if (input.event !== null) {
    const event = input.event;
    if (event.object !== "main" || event.action !== "send" || !event.value.trim() ||
        /[\u0000-\u001f\u007f-\u009f]/u.test(event.value)) throw new Error("invalid_chat_input");
    // The host supplies verified identities and monotonic IDs; the app owns message semantics.
    const message = { id: `m${event.id}`, text: `${event.source}: ${event.value}` };
    messages = [...messages.slice(-15), message];
    events.push({ topic: "message", payload: { id: message.id, text: event.value } });
  }
  return {
    eventVersion: 1,
    state: { messages },
    view: {
      // Appending checks current domain state and does not depend on the displayed list.
      inputBinding: "declaration",
      text: "合成数据聊天 · 仅内存 · TLS 传输加密",
      input: { id: "send", label: "发送合成消息", maxBytes: 512 },
      items: messages,
    },
    events,
  };
};

plugins.register(chat);
