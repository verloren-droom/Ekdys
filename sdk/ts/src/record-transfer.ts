/// <reference lib="dom" />

export function validTransferOptions(timeoutMs: number, maximum: number, signal?: AbortSignal): boolean {
  return Number.isInteger(timeoutMs) && timeoutMs >= 1 && timeoutMs <= maximum &&
    (signal === undefined || (signal !== null && typeof signal.aborted === "boolean" &&
      typeof signal.addEventListener === "function" && typeof signal.removeEventListener === "function"));
}

/** One deadline and one transport signal for every chunk in a record transfer. */
export class RecordTransferDeadline<E extends Error> {
  readonly controller = new AbortController();
  private readonly deadline: number;
  private readonly timer: ReturnType<typeof setTimeout>;
  private rejectStop!: (error: E) => void;
  private readonly stopped = new Promise<never>((_, reject) => { this.rejectStop = reject; });
  failure?: E;

  constructor(
    private readonly caller: AbortSignal | undefined,
    timeoutMs: number,
    private readonly error: (reason: "aborted" | "timeout") => E,
  ) {
    this.deadline = performance.now() + timeoutMs;
    // The caller can abort before the first exchange subscribes.
    void this.stopped.catch(() => {});
    this.timer = setTimeout(() => this.stop("timeout"), timeoutMs);
  }

  private stop(reason: "aborted" | "timeout"): void {
    if (this.failure !== undefined) return;
    this.failure = this.error(reason);
    this.rejectStop(this.failure);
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

  exchange<T>(send: (signal: AbortSignal) => Promise<T>): Promise<T> {
    this.check();
    const pending = Promise.resolve().then(() => {
      this.check();
      return send(this.controller.signal);
    });
    return Promise.race([pending, this.stopped]);
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.caller?.removeEventListener("abort", this.callerAbort);
  }
}
