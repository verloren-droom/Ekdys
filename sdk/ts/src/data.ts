/// <reference lib="dom" />
/** Plugin-selected records; Rust remains the authority for storage and authorization. */
import { validInputSelection, type InputSelection } from "./event-input.js";
import { parseJsonValue, type JsonValue } from "./json.js";
import { errorCode, hasExactFields, ownDataFields, recordId, recordRevision, safeInteger, utf8Bytes, validUnicode } from "./validation.js";

const MAX_REQUEST_BYTES = 16_384;
const MAX_RESULT_BYTES = 24_576;
export const MAX_DATA_VALUE_BYTES = 2_048;
export const MAX_RECORD_BYTES = 65_536;
export const MAX_RECORD_RANGE_BYTES = 8_192;

export type DataRequest = InputSelection & { version: 1; kind: "data" };

/** The host supplies source from the authenticated connection, never a client field. */
export type DataInput = {
  dataVersion: 1;
  state: JsonValue;
  request: { id: number; source: string; action: string; value: string };
  record?: { value: string | null; fileTransferLimit?: string };
  guards?: { value: string | null }[];
  /** A bounded, ordered prefix of the record keys requested by a read projection. */
  projection?: { context: string; values: (string | null)[] };
};

/** Update the selected record, or keep it unchanged and return a private projection. */
export type StorageTransform = { dataVersion: 1; value: string | null; response: string };

/** A canonical positive decimal string; the host validates it before any write. */
export type DataRevision = string;
/** Temporary operations are scoped by the host to this application and
 * authenticated subject. Stopping the application drops all temporary records.
 */
export type StorageAction =
  | { dataVersion: 1; operation: "read" | "read_temporary"; record: string }
  | { dataVersion: 1; operation: "transform"; record: string; guards?: string[]; fileTransferPolicy?: boolean }
  | { dataVersion: 1; operation: "read_range"; record: string; expected: DataRevision | null; offset: number; length: number }
  | { dataVersion: 1; operation: "write_upload"; record: string; expected: DataRevision | null; totalBytes: number }
  | { dataVersion: 1; operation: "write" | "write_temporary"; record: string; expected: DataRevision | null; value: string };
/** Select one controlled record operation from validated business input.
 * Rust owns the encrypted Store, grants, revision/CAS checks and commit result;
 * the handler receives no connection, path, SQL or key and changes no live view.
 * Use the authenticated request.source to enforce the application's record
 * ownership policy; a record name alone does not prove a caller's access.
 */
export type ManagementDirectory = {
  dataVersion: 1;
  operation: "accounts" | { keys: { prefix: string; after: string | null } };
};
/** A read-only answer to an administrator's describe request. No record selection. */
export type ManagementDescription = {
  dataVersion: 1;
  description: {
    title: string;
    labels: Record<string, string>;
    sections: { label: string; icon: string; actions: string[]; rows: string[] }[];
    operations: {
      id: string;
      label: string;
      field?: string;
      confirm?: boolean;
      wordList?: { items: number; bytes: number };
      setting?: string;
      detail?: true;
      search?: { label: string; keyPrefix?: string };
      rowStatus?: { read: string; label: string };
      icon?: "volumeOn" | "volumeOff";
      toggleOff?: { id: string; label: string; icon?: "volumeOn" | "volumeOff" };
    }[];
  };
};

export type DataHandler = (input: DataInput) => StorageAction | StorageTransform | ManagementDirectory
  | ManagementDescription | { dataVersion: 1; records: string[]; context: string };

type DataResultBase = { version: 1; kind: "data_result"; id: number };
export type DataRangeResult = DataResultBase & (
  | { status: "range"; operation: "read_range"; revision: null; totalBytes: null; offset: 0; value: null }
  | { status: "range"; operation: "read_range"; revision: DataRevision; totalBytes: number; offset: number; value: string }
);
export type DataFailureResult = DataResultBase & { status: "rejected" | "unknown"; code: string };
export type DataResult = (DataResultBase & (
  | { status: "read"; operation: "read" | "read_temporary"; revision: null; value: null }
  | { status: "read"; operation: "read" | "read_temporary"; revision: DataRevision; value: string }
  | { status: "committed"; operation: "write" | "write_temporary"; revision: DataRevision; value: null }
  | { status: "read"; operation: "transform"; revision: DataRevision | null; value: string }
  | { status: "committed"; operation: "transform"; revision: DataRevision; value: string }
)) | DataRangeResult | DataFailureResult;

type DataErrorCode = "invalid_data_request" | "invalid_storage_action" | "invalid_data_result";

export class DataValidationError extends Error {
  readonly code: DataErrorCode;

  constructor(code: DataErrorCode) {
    super(code);
    this.name = "DataValidationError";
    this.code = code;
  }
}

function invalid(code: DataErrorCode): never { throw new DataValidationError(code); }

function body(value: unknown): value is string {
  return typeof value === "string" && validUnicode(value) && utf8Bytes(value) <= MAX_DATA_VALUE_BYTES;
}

function object(value: JsonValue, fields: readonly string[], code: DataErrorCode): Record<string, JsonValue> {
  if (value === null || typeof value !== "object" || Array.isArray(value) || !hasExactFields(value, fields)) {
    invalid(code);
  }
  return value;
}

function parse(source: string, maximum: number, code: DataErrorCode): JsonValue {
  try {
    if (typeof source !== "string" || source.length > maximum || utf8Bytes(source) > maximum) invalid(code);
    return parseJsonValue(source);
  } catch {
    invalid(code);
  }
}

/** Build one request using the current snapshot and connection's unused request ID.
 * This neither authorizes the action nor retries an operation after an unknown result.
 */
export function createDataRequest(selection: InputSelection): string {
  const code = "invalid_data_request";
  const fields = ownDataFields(selection, ["id", "revision", "inputRevision", "action", "value"]);
  if (!fields || !validInputSelection(fields)) invalid(code);
  const request: DataRequest = { version: 1, kind: "data", ...fields };
  const serialized = JSON.stringify(request);
  if (utf8Bytes(serialized) > MAX_REQUEST_BYTES) invalid(code);
  return serialized;
}

/** Validate a plugin request; parsing grants no access to a record or namespace. */
export function parseStorageAction(source: string): StorageAction {
  const code = "invalid_storage_action";
  const parsed = parse(source, MAX_REQUEST_BYTES, code);
  const operation = parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
    ? parsed.operation : undefined;
  const readsRecord = operation === "read" || operation === "read_temporary" || operation === "transform";
  const guarded = operation === "transform" && parsed !== null &&
    typeof parsed === "object" && Object.hasOwn(parsed, "guards");
  const policy = operation === "transform" && parsed !== null && typeof parsed === "object" && Object.hasOwn(parsed, "fileTransferPolicy");
  const fields = readsRecord ? ["dataVersion", "operation", "record", ...(guarded ? ["guards"] : []), ...(policy ? ["fileTransferPolicy"] : [])]
    : operation === "read_range" ? ["dataVersion", "operation", "record", "expected", "offset", "length"]
    : operation === "write_upload" ? ["dataVersion", "operation", "record", "expected", "totalBytes"]
    : ["dataVersion", "operation", "record", "expected", "value"];
  const action = object(parsed, fields, code);
  if (action.dataVersion !== 1 || !recordId(action.record)) invalid(code);
  if (readsRecord) {
    if (policy && typeof action.fileTransferPolicy !== "boolean") invalid(code);
    if (guarded) {
      const guards = action.guards;
      if (!Array.isArray(guards) || guards.length < 1 || guards.length > 4 ||
          guards.some(guard => !recordId(guard) || guard === action.record) ||
          new Set(guards).size !== guards.length) invalid(code);
    }
    return parsed as StorageAction;
  }
  if (operation === "read_range") {
    if ((action.expected !== null && !recordRevision(action.expected)) ||
        !safeInteger(action.offset, true) || action.offset > MAX_RECORD_BYTES ||
        !safeInteger(action.length) || action.length > MAX_RECORD_RANGE_BYTES ||
        (action.offset > 0 && action.expected === null)) invalid(code);
    return parsed as StorageAction;
  }
  if (operation === "write_upload") {
    if ((action.expected !== null && !recordRevision(action.expected)) ||
        !safeInteger(action.totalBytes, true) || action.totalBytes > MAX_RECORD_BYTES) invalid(code);
    return parsed as StorageAction;
  }
  if ((operation !== "write" && operation !== "write_temporary") || (action.expected !== null && !recordRevision(action.expected)) || !body(action.value)) {
    invalid(code);
  }
  return parsed as StorageAction;
}

/** A committed result confirms this record transaction, not an event or view commit.
 * No complete receipt or an explicit unknown result requires caller-led reconciliation.
 */
export function parseDataResult(source: string): DataResult {
  return parseResult(source).result;
}

/** Decode exactly one strict range or failure receipt, without parsing or
 * decoding its bytes twice. The returned bytes belong to the caller, which
 * must release them after use. JavaScript's temporary strings cannot be
 * reliably erased; this interface does not promise complete heap erasure.
 */
export function parseRecordRangeResult(source: string): {
  result: DataRangeResult | DataFailureResult; bytes: Uint8Array | null;
} {
  const { result, binary } = parseResult(source);
  if (result.status === "read" || result.status === "committed") invalid("invalid_data_result");
  return { result, bytes: binary === null ? null : Uint8Array.from(binary, character => character.charCodeAt(0)) };
}

function rangeBinary(value: JsonValue | undefined, remaining: number): string {
  const code = "invalid_data_result";
  if (typeof value !== "string" || value.length > Math.ceil(MAX_RECORD_RANGE_BYTES / 3) * 4 ||
      !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/u.test(value)) invalid(code);
  const decodedLength = value.length / 4 * 3 - (value.endsWith("==") ? 2 : value.endsWith("=") ? 1 : 0);
  if (decodedLength > MAX_RECORD_RANGE_BYTES || decodedLength > remaining) invalid(code);
  let binary: string;
  try {
    binary = atob(value);
  } catch {
    invalid(code);
  }
  if (binary.length !== decodedLength || btoa(binary) !== value) invalid(code);
  return binary;
}

function parseResult(source: string): { result: DataResult; binary: string | null } {
  const code = "invalid_data_result";
  const parsed = parse(source, MAX_RESULT_BYTES, code);
  const status = parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
    ? parsed.status : undefined;
  const failure = status === "rejected" || status === "unknown";
  const fields = ["version", "kind", "id", "status"];
  if (failure) fields.push("code");
  else {
    fields.push("operation", "revision", "value");
    if (status === "range") fields.push("totalBytes", "offset");
  }
  const result = object(parsed, fields, code);
  let binary: string | null = null;
  if (result.version !== 1 || result.kind !== "data_result" || !safeInteger(result.id, failure)) invalid(code);
  if (failure) {
    if (!errorCode(result.code)) invalid(code);
    const unknown = result.code === "storage_commit_unknown" || result.code === "storage_commit_unknown_rollback_failed";
    if ((status === "unknown") !== unknown) invalid(code);
  } else if (result.operation === "transform" && (status === "read" || status === "committed")) {
    if (!body(result.value) || (!(status === "read" && result.revision === null) &&
        !recordRevision(result.revision))) invalid(code);
  } else if (status === "read" && (result.operation === "read" || result.operation === "read_temporary")) {
    if (result.revision === null ? result.value !== null : !recordRevision(result.revision) || !body(result.value)) invalid(code);
  } else if (status === "committed" && (result.operation === "write" || result.operation === "write_temporary")) {
    if (!recordRevision(result.revision) || result.value !== null) invalid(code);
  } else if (status === "range" && result.operation === "read_range") {
    if (!safeInteger(result.offset, true) || result.offset > MAX_RECORD_BYTES) invalid(code);
    if (result.revision === null) {
      if (result.offset !== 0 || result.totalBytes !== null || result.value !== null) invalid(code);
    } else {
      if (!recordRevision(result.revision) || !safeInteger(result.totalBytes, true) ||
          result.totalBytes > MAX_RECORD_BYTES || result.offset > result.totalBytes) invalid(code);
      binary = rangeBinary(result.value, result.totalBytes - result.offset);
    }
  } else {
    invalid(code);
  }
  return { result: parsed as DataResult, binary };
}
