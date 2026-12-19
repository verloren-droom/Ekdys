/** Bounded declarations and local composition; Rust owns registration and authorization. */
import type { ExtensionEvent, ExtensionHandler, ExtensionInvocation } from "./event.js";
import { validApiExport, type PluginApiExport } from "./plugin-api.js";
import { displayTitle, hasExactFields, shortIdentifier } from "./validation.js";
import { isLocaleTag } from "./locale.js";

export const MAX_CONTRIBUTIONS = 8;

/** Manifest-side event selection. Omitted/empty contributions subscribe to no
 * topics; IDs and topics must each be unique within the bounded declaration.
 * Required event capabilities and their exact application scope remain separate.
 */
type EventSubscription = {
  type: "event.subscription";
  id: string;
  topic: string;
};
const badgeTypes = ["mismatch", "count", "update"] as const;
type NavigationBadgeType = typeof badgeTypes[number];
type BadgeOrder = [NavigationBadgeType, NavigationBadgeType, NavigationBadgeType];
export type PluginContribution =
  | EventSubscription
  | PluginApiExport
  | { type: "ui.navigation"; label: string; labels?: Record<string, string>; badgeOrder?: BadgeOrder }
  | { type: "ui.server-connection" }
  | { type: "ui.administration" };

/** Local callback paired with a matching manifest contribution. Returning null
 * makes no application request; a returned action/value is only an invocation
 * proposal that Rust must authorize and the application must validate.
 */
export type ExtensionRegistration = Readonly<{
  id: string;
  topic: string;
  handle: (event: ExtensionEvent) => ExtensionInvocation | null;
}>;

// Both boundaries enforce the same names and uniqueness. A worker only
// needs its callback map, so it can omit manifest and UI validation entirely.
function availableSubscription(
  id: unknown, topic: unknown, ids: ReadonlySet<string>, topics: { has(topic: string): boolean },
): boolean {
  return shortIdentifier(id) && shortIdentifier(topic) && !ids.has(id) && !topics.has(topic);
}

/** Internal shared declaration check; callers own their boundary's error type. */
export function validateContributions(
  value: unknown, invalid: () => never,
): PluginContribution[] {
  if (!Array.isArray(value) || value.length > MAX_CONTRIBUTIONS) invalid();
  const ids = new Set<string>();
  const topics = new Set<string>();
  const operations = new Set<string>();
  const result: PluginContribution[] = [];
  let navigation = false;
  let serverConnection = false;
  let administration = false;
  for (const entry of value) {
    if (entry === null || typeof entry !== "object" || Array.isArray(entry)) invalid();
    if (entry.type === "api.export") {
      if (!validApiExport(entry)) invalid();
      const key = entry.api + "/" + entry.operation;
      if (operations.has(key)) invalid();
      operations.add(key);
      result.push(entry);
      continue;
    }
    if (entry.type === "ui.navigation") {
      const hasLabels = Object.hasOwn(entry, "labels");
      const hasBadgeOrder = Object.hasOwn(entry, "badgeOrder");
      const fields = ["type", "label", ...(hasLabels ? ["labels"] : []), ...(hasBadgeOrder ? ["badgeOrder"] : [])];
      if (navigation || !hasExactFields(entry, fields) ||
          !displayTitle(entry.label)) invalid();
      const labels = entry.labels;
      if (hasLabels && (labels === null || typeof labels !== "object" || Array.isArray(labels) ||
          Object.entries(labels).some(([language, text]) =>
            !isLocaleTag(language) || !displayTitle(text)))) invalid();
      const badgeOrder = entry.badgeOrder;
      if (hasBadgeOrder && (!Array.isArray(badgeOrder) || badgeOrder.length !== badgeTypes.length ||
          !badgeTypes.every(badge => badgeOrder.includes(badge)))) invalid();
      navigation = true;
      result.push({ type: "ui.navigation", label: entry.label, ...(hasLabels ? { labels } : {}),
        ...(hasBadgeOrder ? { badgeOrder: badgeOrder as BadgeOrder } : {}) });
      continue;
    }
    if (entry.type === "ui.server-connection") {
      if (serverConnection || !hasExactFields(entry, ["type"])) invalid();
      serverConnection = true;
      result.push({ type: "ui.server-connection" });
      continue;
    }
    if (entry.type === "ui.administration") {
      if (administration || !hasExactFields(entry, ["type"])) invalid();
      administration = true;
      result.push({ type: "ui.administration" });
      continue;
    }
    if (!hasExactFields(entry, ["type", "id", "topic"]) ||
        entry.type !== "event.subscription" || !availableSubscription(entry.id, entry.topic, ids, topics)) invalid();
    ids.add(entry.id);
    topics.add(entry.topic);
    result.push({ type: "event.subscription", id: entry.id, topic: entry.topic });
  }
  return result;
}

function invalidRegistration(): never { throw new Error("invalid_extension_registration"); }
function invalidInput(): never { throw new Error("invalid_extension_event"); }

/** Compose synchronous topic handlers for a single worker invocation.
 *
 * Use this for small event-driven extensions, such as acknowledging an
 * application's message. The manifest must independently declare each matching
 * subscription and the subscribe/read/invoke permissions for that application.
 * The helper copies the registration table, rejects conflicts, returns no
 * invocation for an unmatched topic, and propagates callback failures.
 * Callbacks must be synchronous; this does not provide async tasks or I/O.
 * Every invocation has a fresh process/VM, so local variables are not durable
 * state. Rust owns delivery, current authorization and final commit checks.
 *
 * @example
 * ```ts
 * import { createExtensionHandler, type ExtensionHandler } from "@ekdys/plugin-sdk";
 * declare global { var handle: ExtensionHandler; }
 * globalThis.handle = createExtensionHandler([
 *   { id: "acknowledge-message", topic: "message",
 *     handle: () => ({ action: "send", value: "Acknowledged" }) },
 * ]);
 * ```
 * Bundle the runtime import into a standalone plugin.js for the worker; the
 * worker provides neither a module loader nor Node/browser globals.
 */
export function createExtensionHandler(
  registrations: readonly ExtensionRegistration[],
): ExtensionHandler {
  if (!Array.isArray(registrations) || registrations.length > MAX_CONTRIBUTIONS) invalidRegistration();
  const ids = new Set<string>();
  const handlers = new Map<string, ExtensionRegistration["handle"]>();
  for (const registration of registrations) {
    if (registration === null || typeof registration !== "object" || Array.isArray(registration) ||
        !hasExactFields(registration, ["id", "topic", "handle"])) invalidRegistration();
    const { id, topic, handle } = registration;
    if (typeof handle !== "function" || !availableSubscription(id, topic, ids, handlers)) invalidRegistration();
    ids.add(id);
    handlers.set(topic, handle);
  }
  return (input) => {
    if (input === null || typeof input !== "object" || Array.isArray(input) ||
        input.eventVersion !== 1 || input.state !== null || input.event === null ||
        typeof input.event !== "object" || Array.isArray(input.event) ||
        input.event.object !== "main" || input.event.depth !== 0 ||
        !shortIdentifier(input.event.topic)) invalidInput();
    const handle = handlers.get(input.event.topic);
    return { eventVersion: 1, invocation: handle === undefined ? null : handle(input.event) };
  };
}
