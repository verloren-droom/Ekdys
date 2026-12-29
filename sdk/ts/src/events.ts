import { createExtensionHandler, type ExtensionRegistration } from "./contribution.js";
import { register as registerPlugin } from "./plugins.js";

export { createEventClient as bind } from "./event-client.js";
export {
  eventRequest as request, parseEventView as parseView,
  parsePublishedEvent as parsePublished, parseEventResult as parseResult,
} from "./event.js";

/** Register all local subscriptions for this worker at once. */
export function register(...subscriptions: ExtensionRegistration[]): void {
  registerPlugin(createExtensionHandler(subscriptions));
}
