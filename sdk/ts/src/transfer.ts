/// <reference lib="dom" />
import { ownDataFields, safeInteger } from "./validation.js";

/** Retain the transport's independently allocated ID before decoding its receipt. */
export function recordReply(value: unknown, previous: number) {
  const reply = ownDataFields(value, ["id", "receipt"]);
  if (reply && safeInteger(reply.id) && reply.id > previous && typeof reply.receipt === "string") {
    return { id: reply.id, receipt: reply.receipt };
  }
}

/** A single own string, read without calling transport-provided accessors. */
export function transportReply(value: unknown): { result: string } | { error: string } | undefined {
  if (value === null || typeof value !== "object") return;
  try {
    const fields = Object.getOwnPropertyDescriptors(value);
    if (Reflect.ownKeys(fields).length !== 1) return;
    for (const name of ["result", "error"] as const) {
      const field = fields[name];
      if (field?.enumerable && "value" in field && typeof field.value === "string") {
        return name === "result" ? { result: field.value } : { error: field.value };
      }
    }
  } catch {
    // An unreadable response cannot establish the outcome of a dispatched request.
  }
}

export type RecordTransferOptions = { signal?: AbortSignal; timeoutMs?: number };

export function validTransferOptions(timeoutMs: number, maximum: number, signal?: AbortSignal): boolean {
  return Number.isInteger(timeoutMs) && timeoutMs >= 1 && timeoutMs <= maximum &&
    (signal === undefined || (signal !== null && typeof signal.aborted === "boolean" &&
      typeof signal.addEventListener === "function" && typeof signal.removeEventListener === "function"));
}

/** One deadline and one transport signal for a complete operation. */
export class TransferDeadline<E extends Error> {
  readonly controller = new AbortController();
  private readonly deadline: number;
  private readonly timer: ReturnType<typeof setTimeout>;
  private rejectPending: ((error: E) => void) | undefined;
  failure?: E;

  constructor(
    private readonly caller: AbortSignal | undefined,
    timeoutMs: number,
    private readonly error: (reason: "aborted" | "timeout") => E,
  ) {
    this.deadline = performance.now() + timeoutMs;
    this.timer = setTimeout(() => this.stop("timeout"), timeoutMs);
  }

  private stop(reason: "aborted" | "timeout"): void {
    if (this.failure !== undefined) return;
    this.failure = this.error(reason);
    this.rejectPending?.(this.failure);
    this.controller.abort();
  }

  private readonly callerAbort = () => this.stop("aborted");

  listen(): void {
    this.caller?.addEventListener("abort", this.callerAbort, { once: true });
  }

  check(): void {
    if (this.caller?.aborted) this.stop("aborted");
    if (this.failure === undefined && performance.now() >= this.deadline) this.stop("timeout");
    if (this.failure !== undefined) throw this.failure;
  }

  async exchange<T>(send: (signal: AbortSignal) => Promise<T>): Promise<T> {
    // Allow cancellation before dispatch. Exchanges are sequential, so only
    // the current reply needs a cancellation handler, even across many chunks.
    await Promise.resolve();
    this.check();
    try {
      return await new Promise<T>((resolve, reject) => {
        this.rejectPending = reject;
        Promise.resolve(send(this.controller.signal)).then(resolve, reject);
      });
    } finally {
      this.rejectPending = undefined;
    }
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.caller?.removeEventListener("abort", this.callerAbort);
  }
}
