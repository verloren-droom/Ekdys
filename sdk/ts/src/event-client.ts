/** Explicit route binding to the same public input operation. Rust owns the
 * endpoint, subject, grants, request floor and commit. No fallback or replay.
 */
import { parseJsonValue } from "./json.js";
import { validInputSelection, type InputSelection } from "./event-input.js";
import { ownDataFields, safeInteger } from "./validation.js";

export type EventRoute = "server" | "peer";
export type EventInputRequest = InputSelection & { version: 1; kind: "input" };
export type EventReceipt = {
  version: 1;
  kind: "result";
  id: number;
  status: "accepted";
  code: "memory_accepted";
  revision: number;
};
export type EventTransport = (request: string) => Promise<string>;

export class EventCallError extends Error {
  constructor(readonly code: string) {
    super(code);
    this.name = "EventCallError";
  }
}

function checkedRequest(value: EventInputRequest): EventInputRequest {
  const fields = ownDataFields(value, ["version", "kind", "id", "revision", "inputRevision", "action", "value"]);
  if (!fields || fields.version !== 1 || fields.kind !== "input" || !validInputSelection(fields)) {
    throw new EventCallError("event_request_invalid");
  }
  return { ...fields } as EventInputRequest;
}

function checkedReceipt(source: string, expectedId: number): EventReceipt {
  const fields = ownDataFields(parseJsonValue(source), ["version", "kind", "id", "status", "code", "revision"]);
  if (!fields || fields.version !== 1 || fields.kind !== "result" || fields.id !== expectedId ||
      fields.status !== "accepted" || fields.code !== "memory_accepted" || !safeInteger(fields.revision)) {
    throw new EventCallError("event_result_unknown");
  }
  return { ...fields } as EventReceipt;
}

/** Trusted assembly fixes the authenticated target for this client's lifetime. */
export function createEventClient(route: EventRoute, transports: Partial<Record<EventRoute, EventTransport>>) {
  if (route !== "server" && route !== "peer") throw new EventCallError("event_route_invalid");
  const transport = transports[route];
  if (typeof transport !== "function") throw new EventCallError("event_route_unavailable");

  return {
    async input(value: EventInputRequest): Promise<EventReceipt> {
      const request = checkedRequest(value);
      try {
        const response = await transport(JSON.stringify(request));
        return checkedReceipt(response, request.id);
      } catch {
        throw new EventCallError("event_result_unknown");
      }
    },
  };
}
