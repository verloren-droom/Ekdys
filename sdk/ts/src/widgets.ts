import { register as registerPlugin } from "./plugins.js";
import { WIDGET_VERSION, type WidgetHandler, type WidgetInput } from "./widget.js";

export { localizeWidget as localize } from "./widget-text.js";
export { parseWidgetSnapshot as parseSnapshot } from "./widget.js";

/** Register a synchronous widget reducer for this plugin's isolated worker. */
export function register(render: WidgetHandler): void {
  if (typeof render !== "function") throw new TypeError("invalid_widget_handler");
  function handle(input: WidgetInput) {
    if (input.widgetVersion !== WIDGET_VERSION) throw new Error("invalid_widget");
    const result = render(input);
    if (!result || typeof result !== "object" || "then" in result) throw new TypeError("invalid_widget_output");
    const payload = "view" in result ? { ...result, widgetVersion: WIDGET_VERSION } : result;
    return { capability: "host.echo", payload };
  }
  registerPlugin(handle);
}
