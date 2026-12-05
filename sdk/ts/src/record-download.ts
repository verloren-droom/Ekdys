/// <reference lib="dom" />
/** Sequential bounded reads; the bound transport and Rust own identity and authorization. */
import { RecordTransferDeadline, validTransferOptions } from "./record-transfer.js";
import {
  DataValidationError, MAX_RECORD_BYTES, MAX_RECORD_RANGE_BYTES, parseRecordRangeResult,
  type DataRevision,
} from "./data.js";

export type RecordRangeRequest = Readonly<{
  operation: "read_range"; expected: DataRevision | null; offset: number; length: number;
}>;

/** Bind this callback to one authenticated subject and connection for the whole
 * download. Allocate and retain a strictly increasing id before sending, then
 * return that expected id alongside the raw receipt; never learn it from the receipt.
 * Disconnection, expiry, identity change or connection replacement must reject
 * this operation. This SDK cannot verify or authorize transport rebinding.
 * The callback owns transport cleanup and must observe signal to stop its I/O.
 */
export type RecordRangeExchange = (
  request: RecordRangeRequest, signal: AbortSignal,
) => Promise<{ id: number; receipt: string }>;

export type RecordDownload =
  | { revision: null; value: null }
  | { revision: DataRevision; value: Uint8Array };

export type RecordDownloadOptions = { signal?: AbortSignal; timeoutMs?: number };
type RecordDownloadErrorCode = "invalid_record_download" | "record_download_aborted" |
  "record_download_timeout" | "record_download_failed" | "record_download_rejected";

export class RecordDownloadError extends Error {
  readonly code: RecordDownloadErrorCode;
  readonly rejectionCode: string | undefined;

  constructor(code: RecordDownloadErrorCode, rejectionCode?: string) {
    super(code);
    this.name = "RecordDownloadError";
    this.code = code;
    this.rejectionCode = rejectionCode;
  }
}

function invalidResult(): never { throw new DataValidationError("invalid_data_result"); }

/** Consume at most eight sequential ranges without retries or partial delivery.
 * One total deadline includes callback waiting and validation. On failure the
 * SDK erases its owned byte buffers, stops waiting and aborts the callback's
 * signal even if that callback does not cooperate. Late receipts are ignored;
 * the callback still owns its I/O resources. JS strings and caller-held copies
 * cannot be reliably erased. On success ownership of value passes to caller.
 */
export async function downloadRecord(
  exchange: RecordRangeExchange, options: RecordDownloadOptions = {},
): Promise<RecordDownload> {
  if (typeof exchange !== "function" || options === null || typeof options !== "object") {
    throw new RecordDownloadError("invalid_record_download");
  }
  const { signal } = options;
  const timeoutMs = options.timeoutMs === undefined ? 10_000 : options.timeoutMs;
  if (!validTransferOptions(timeoutMs, 30_000, signal)) {
    throw new RecordDownloadError("invalid_record_download");
  }
  if (signal?.aborted) throw new RecordDownloadError("record_download_aborted");
  let aggregate: Uint8Array | undefined;
  const transfer = new RecordTransferDeadline(signal, timeoutMs, reason =>
    new RecordDownloadError(reason === "aborted" ? "record_download_aborted" : "record_download_timeout"));
  try {
    transfer.listen();
    let expected: DataRevision | null = null;
    let total: number | undefined;
    let offset = 0;
    let lastId = 0;
    for (let round = 0; round < Math.ceil(MAX_RECORD_BYTES / MAX_RECORD_RANGE_BYTES); round++) {
      const length = total === undefined ? MAX_RECORD_RANGE_BYTES : Math.min(MAX_RECORD_RANGE_BYTES, total - offset);
      const request: RecordRangeRequest = { operation: "read_range", expected, offset, length };
      const reply = await transfer.exchange(signal => exchange(request, signal));
      transfer.check();
      if (reply === null || typeof reply !== "object" || !Number.isSafeInteger(reply.id) || reply.id <= lastId ||
          typeof reply.receipt !== "string") invalidResult();
      const { result, bytes } = parseRecordRangeResult(reply.receipt);
      try {
        if (result.id !== reply.id) invalidResult();
        lastId = reply.id;
        if (result.status === "rejected") throw new RecordDownloadError("record_download_rejected", result.code);
        if (result.status !== "range") invalidResult();
        if (result.revision === null) {
          if (round !== 0 || bytes !== null) invalidResult();
          transfer.check();
          return { revision: null, value: null };
        }
        if (result.offset !== offset || bytes === null ||
            bytes.length !== Math.min(length, result.totalBytes - offset)) invalidResult();
        if (total === undefined) {
          total = result.totalBytes;
          expected = result.revision;
          aggregate = new Uint8Array(total);
        }
        if (result.revision !== expected || result.totalBytes !== total) invalidResult();
        aggregate!.set(bytes, offset);
        offset += bytes.length;
        transfer.check();
        if (offset === total) {
          const value = aggregate!;
          aggregate = undefined;
          return { revision: result.revision, value };
        }
      } finally {
        bytes?.fill(0);
      }
    }
    return invalidResult();
  } catch (error) {
    transfer.controller.abort();
    if (transfer.failure !== undefined) throw transfer.failure;
    if (error instanceof RecordDownloadError || error instanceof DataValidationError) throw error;
    throw new RecordDownloadError("record_download_failed");
  } finally {
    aggregate?.fill(0);
    transfer.dispose();
  }
}
