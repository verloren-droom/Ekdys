/// <reference lib="dom" />
/** Bounded record uploads; the bound transport and Rust retain all authority. */
import { recordReply, TransferDeadline, validTransferOptions, type RecordTransferOptions } from "./transfer.js";
import { inputFields, validInputSelection, type InputSelection } from "./event-input.js";
import { MAX_RECORD_BYTES, type DataRevision } from "./data.js";
import { parseJsonValue } from "./json.js";
import { errorCode, hasExactFields, operationOf, ownDataFields, recordRevision, safeInteger, utf8Bytes } from "./validation.js";

export const MAX_RECORD_UPLOAD_CHUNK_BYTES = 4_096;
const MAX_RESULT_BYTES = 1_024;
const MAX_UPLOAD_TIMEOUT_MS = 1_000;

export type RecordUploadRequest = Readonly<
  | { operation: "begin"; totalBytes: number }
  | { operation: "append"; uploadId: number; offset: number; value: string }
>;

/** Bind the callback to one authenticated subject and connection throughout.
 * Allocate and retain the shared connection request ID before sending; return
 * that ID independently of the receipt. For begin, bind action/value and the
 * current view revisions in the transport; its business metadata must select
 * request.totalBytes. Rust selects and authorizes the actual record and CAS.
 * Disconnection, expiry, identity change or connection replacement must reject
 * the operation. The callback owns I/O cleanup and must observe signal.
 */
export type RecordUploadExchange = (
  request: RecordUploadRequest, signal: AbortSignal,
) => Promise<{ id: number; receipt: string }>;

export type RecordUpload = { uploadId: number; recordRevision: DataRevision };

type ResultBase = { version: 1; kind: "upload_result"; id: number; uploadId: number };
export type RecordUploadResult = ResultBase & (
  | { status: "staged"; code: "upload_staged"; nextOffset: number; totalBytes: number }
  | { status: "committed"; code: "storage_committed"; recordRevision: DataRevision }
  | { status: "cancelled"; code: "upload_cancelled" }
  | { status: "rejected"; code: string }
  | { status: "unknown"; code: "storage_commit_unknown" | "storage_commit_unknown_rollback_failed" }
);

type UploadValidationErrorCode = "invalid_upload_request" | "invalid_upload_result";
export class RecordUploadValidationError extends Error {
  readonly code: UploadValidationErrorCode;

  constructor(code: UploadValidationErrorCode) {
    super(code);
    this.name = "RecordUploadValidationError";
    this.code = code;
  }
}

type RecordUploadErrorCode = "invalid_record_upload" | "record_upload_aborted" |
  "record_upload_timeout" | "record_upload_failed" | "record_upload_rejected" | "record_upload_unknown";

export class RecordUploadError extends Error {
  readonly code: RecordUploadErrorCode;
  readonly detailCode: string | undefined;
  readonly uploadId: number | undefined;

  constructor(code: RecordUploadErrorCode, detailCode?: string, uploadId?: number, options?: ErrorOptions) {
    super(code, options);
    this.name = "RecordUploadError";
    this.code = code;
    this.detailCode = detailCode;
    this.uploadId = uploadId;
  }
}

function invalid(code: UploadValidationErrorCode): never { throw new RecordUploadValidationError(code); }

export type UploadRequestOptions =
  | (InputSelection & { operation: "begin" })
  | { operation: "append"; id: number; uploadId: number; offset: number; value: string }
  | { operation: "cancel"; id: number; uploadId: number };

/** Build one wire request. Cancellation cannot undo a committed append. */
export function uploadRequest(options: UploadRequestOptions): string {
  const operation = operationOf(options);
  const code = "invalid_upload_request";
  if (operation === "begin") {
    const fields = ownDataFields(options, ["operation", ...inputFields]);
    if (!fields || fields.operation !== operation || !validInputSelection(fields)) invalid(code);
    return JSON.stringify({ version: 1, kind: "upload", ...fields });
  }
  if (operation === "cancel") {
    const fields = ownDataFields(options, ["operation", "id", "uploadId"]);
    if (!fields || fields.operation !== operation || !safeInteger(fields.id) || !safeInteger(fields.uploadId)) invalid(code);
    return JSON.stringify({ version: 1, kind: "upload", ...fields });
  }
  const fields = ownDataFields(options, ["operation", "id", "uploadId", "offset", "value"]);
  if (!fields || fields.operation !== "append") invalid(code);
  const { id, uploadId, offset, value } = fields;
  if (!safeInteger(id) || !safeInteger(uploadId) || !safeInteger(offset, true) || offset > MAX_RECORD_BYTES ||
      typeof value !== "string" || value.length > Math.ceil(MAX_RECORD_UPLOAD_CHUNK_BYTES / 3) * 4 ||
      !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/u.test(value)) invalid(code);
  const length = value.length / 4 * 3 - (value.endsWith("==") ? 2 : value.endsWith("=") ? 1 : 0);
  if (length > MAX_RECORD_UPLOAD_CHUNK_BYTES || offset + length > MAX_RECORD_BYTES) invalid(code);
  try {
    if (btoa(atob(value)) !== value) invalid(code);
  } catch {
    invalid(code);
  }
  return JSON.stringify({ version: 1, kind: "upload", operation: "append", id, uploadId, offset, value });
}

/** Validate exact fields before any consumer can accept staged or committed. */
export function parseRecordUploadResult(source: string): RecordUploadResult {
  const code = "invalid_upload_result";
  try {
    if (typeof source !== "string" || source.length > MAX_RESULT_BYTES || utf8Bytes(source) > MAX_RESULT_BYTES) invalid(code);
    const result = parseJsonValue(source);
    if (result === null || typeof result !== "object" || Array.isArray(result)) invalid(code);
    const fields = ["version", "kind", "id", "uploadId", "status", "code"];
    if (result.status === "staged") fields.push("nextOffset", "totalBytes");
    if (result.status === "committed") fields.push("recordRevision");
    if (!hasExactFields(result, fields) || result.version !== 1 || result.kind !== "upload_result") invalid(code);
    const failure = result.status === "rejected" || result.status === "unknown";
    if (!safeInteger(result.id, failure) || !safeInteger(result.uploadId, failure)) invalid(code);
    if (result.status === "staged") {
      if (result.code !== "upload_staged" || !safeInteger(result.nextOffset, true) ||
          !safeInteger(result.totalBytes, true) || result.totalBytes > MAX_RECORD_BYTES ||
          result.nextOffset > result.totalBytes) invalid(code);
    } else if (result.status === "committed") {
      if (result.code !== "storage_committed" || !recordRevision(result.recordRevision)) invalid(code);
    } else if (result.status === "cancelled") {
      if (result.code !== "upload_cancelled") invalid(code);
    } else if (failure) {
      if (!errorCode(result.code)) invalid(code);
      const unknown = result.code === "storage_commit_unknown" || result.code === "storage_commit_unknown_rollback_failed";
      if ((result.status === "unknown") !== unknown ||
          result.code === "upload_staged" || result.code === "storage_committed" || result.code === "upload_cancelled") invalid(code);
    } else invalid(code);
    return result as RecordUploadResult;
  } catch {
    invalid(code);
  }
}

/** Upload one immutable snapshot through at most 17 sequential exchanges.
 * No automatic retry or cancel is sent. Only a complete committed receipt is
 * success; losing the final append receipt requires explicit read/CAS recovery.
 * One total deadline includes transport and validation, matching the host's
 * maximum one-second upload lifetime. Caller bytes remain caller-owned; the
 * SDK erases its single snapshot in all outcomes. JS strings and external
 * copies cannot be reliably erased.
 */
export async function uploadRecord(
  exchange: RecordUploadExchange, bytes: Uint8Array, options: RecordTransferOptions = {},
): Promise<RecordUpload> {
  if (typeof exchange !== "function" || !(bytes instanceof Uint8Array) || bytes.byteLength > MAX_RECORD_BYTES ||
      options === null || typeof options !== "object") throw new RecordUploadError("invalid_record_upload");
  const { signal, timeoutMs = MAX_UPLOAD_TIMEOUT_MS } = options;
  if (!validTransferOptions(timeoutMs, MAX_UPLOAD_TIMEOUT_MS, signal)) {
    throw new RecordUploadError("invalid_record_upload");
  }
  if (signal?.aborted) throw new RecordUploadError("record_upload_aborted");
  const snapshot = new Uint8Array(bytes);
  const totalBytes = snapshot.length;
  let uploadId: number | undefined;
  let lastId = 0;
  let finalDispatched = false;
  const transfer = new TransferDeadline(signal, timeoutMs, reason =>
    new RecordUploadError(reason === "aborted" ? "record_upload_aborted" : "record_upload_timeout", undefined, uploadId));
  const exchangeResult = async (request: RecordUploadRequest, final: boolean): Promise<RecordUploadResult> => {
    const reply = recordReply(await transfer.exchange(signal => {
      if (final) finalDispatched = true;
      return exchange(request, signal);
    }), lastId);
    transfer.check();
    if (!reply) invalid("invalid_upload_result");
    const result = parseRecordUploadResult(reply.receipt);
    if (result.id !== reply.id || result.uploadId !== (uploadId === undefined ? reply.id : uploadId)) invalid("invalid_upload_result");
    lastId = reply.id;
    if (result.status === "rejected") throw new RecordUploadError("record_upload_rejected", result.code, result.uploadId);
    if (result.status === "unknown") throw new RecordUploadError("record_upload_unknown", result.code, result.uploadId);
    return result;
  };
  try {
    transfer.listen();
    const begun = await exchangeResult({ operation: "begin", totalBytes }, false);
    if (begun.status !== "staged" || begun.nextOffset !== 0 || begun.totalBytes !== totalBytes) invalid("invalid_upload_result");
    uploadId = begun.uploadId;
    let offset = 0;
    do {
      transfer.check();
      const length = Math.min(MAX_RECORD_UPLOAD_CHUNK_BYTES, totalBytes - offset);
      let binary = "";
      for (let index = 0; index < length; index++) binary += String.fromCharCode(snapshot[offset + index]!);
      const final = offset + length === totalBytes;
      const result = await exchangeResult({ operation: "append", uploadId, offset, value: btoa(binary) }, final);
      offset += length;
      if (final) {
        if (result.status !== "committed") invalid("invalid_upload_result");
        transfer.check();
        return { uploadId, recordRevision: result.recordRevision };
      }
      if (result.status !== "staged" || result.nextOffset !== offset || result.totalBytes !== totalBytes) invalid("invalid_upload_result");
    } while (offset < totalBytes);
    return invalid("invalid_upload_result");
  } catch (error) {
    transfer.controller.abort();
    if (error instanceof RecordUploadError && (error.code === "record_upload_rejected" || error.code === "record_upload_unknown")) throw error;
    const cause = transfer.failure ?? error;
    const detailCode = cause instanceof RecordUploadError || cause instanceof RecordUploadValidationError
      ? cause.code : "record_upload_failed";
    if (finalDispatched) throw new RecordUploadError("record_upload_unknown", detailCode, uploadId, { cause });
    if (cause instanceof RecordUploadError || cause instanceof RecordUploadValidationError) throw cause;
    throw new RecordUploadError("record_upload_failed", undefined, uploadId, { cause });
  } finally {
    snapshot.fill(0);
    transfer.dispose();
  }
}
