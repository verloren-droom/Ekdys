// A type expression preserves a standalone script without runtime imports.
var handle: import("../../../../sdk/ts/dist/ekdys-sdk.js").PluginHandler;

globalThis.handle = (input) => {
  if (input === null || typeof input !== "object" || Array.isArray(input) ||
      input.widgetVersion !== 1) throw new Error("invalid_widget_input");
  let count: number;
  if (input.state === null && input.event === null) {
    count = 0;
  } else {
    const state = input.state;
    const event = input.event;
    if (state === null || typeof state !== "object" || Array.isArray(state) ||
        typeof state.count !== "number" || !Number.isSafeInteger(state.count) || state.count < 0 ||
        (event !== null && (typeof event !== "object" || Array.isArray(event)))) {
      throw new Error("invalid_widget_input");
    }
    if (event === null) {
      count = state.count;
    } else if (event.action === "increment" && state.count < Number.MAX_SAFE_INTEGER) {
      count = state.count + 1;
    } else if (event.action === "reset") {
      count = 0;
    } else {
      throw new Error("invalid_widget_input");
    }
  }
  return {
    capability: "host.echo",
    payload: {
      widgetVersion: 1,
      state: { count },
      view: {
        trayLabel: "Counter",
        statusItems: [{ id: "counter", label: `Count: ${count}`, action: "increment" }],
        text: `Count: ${count}`,
        actions: [
          { id: "increment", label: "Increment" },
          { id: "reset", label: "Reset" },
        ],
      },
    },
  };
};
