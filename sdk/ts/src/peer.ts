/** Optional client-plugin P2P exchange. CLI owns identities, network, consent
 * and cancellation. No raw socket, certificate/key or plugin selector is sent.
 * Each call requests its own peer/data release approval; it is never retried.
 */
import { TransferDeadline, transportReply, validTransferOptions } from "./transfer.js";
import { readUniqueJson } from "./json.js";
import { dottedIdentifier, hexIdentifier, ownDataFields } from "./validation.js";

export const MAX_PEER_BYTES = 16384;
export interface PeerRequest {
  peerVersion: 1;
  mode: "connect" | "listen";
  peerSha256: string;
  scope: string;
  payloadHex: string;
}
type PeerInput = Pick<PeerRequest, "mode" | "peerSha256" | "scope"> & { data: Uint8Array };
export interface PeerOptions extends PeerInput {
  signal?: AbortSignal;
  /** Only tighten the original maximum lifetime; never refresh Rust's budget. */
  timeoutMs?: number;
}
/** Worker deadlines and cancellation belong to the parent process. */
export interface WorkerPeerOptions extends PeerInput {
  signal?: never;
  timeoutMs?: never;
}
/** Supplied by trusted CLI assembly, which binds the real calling plugin and
 * routes its original request through Host on-use approval and final checks.
 * GUI and plugins cannot implement this binding as an authorization source.
 */
export type PeerExchange = (request: PeerRequest, signal?: AbortSignal) => Promise<{ result: string } | { error: string }>;
export interface PeerClient { exchange: (options: PeerOptions) => Promise<Uint8Array> }
export class PeerError extends Error {
  constructor(readonly code: string) { super(code); this.name = "PeerError"; }
}
const errors = new Set([
  "permission_denied", "interaction_required", "policy_denied", "capability_undeclared",
  "plugin_missing", "plugin_disabled", "authorization_locked", "stale_ticket", "capability_changed",
  "dependency_unavailable", "invalid_lifetime", "invalid_authorization_policy",
  "peer_request_invalid", "peer_reference_invalid", "peer_scope_invalid", "peer_selection_mismatch",
  "peer_binding_consumed", "peer_binding_invalid",
  "peer_cancelled", "peer_deadline_exceeded", "peer_identity_rejected", "peer_scope_mismatch",
  "peer_protocol_rejected", "peer_payload_too_large", "peer_connect_failed", "peer_listen_failed",
  "peer_accept_failed", "peer_tls_rejected", "peer_tls_unavailable", "peer_material_invalid",
  "peer_revocation_reference_invalid", "peer_revocation_reference_mismatch", "peer_revocation_invalid",
  "peer_pairing_key_invalid", "peer_pairing_profile_invalid", "peer_pairing_hash_invalid", "peer_pairing_hash_mismatch",
  "peer_pairing_target_invalid", "peer_pairing_unavailable", "peer_pairing_busy", "peer_pairing_failed",
  "peer_pairing_cleanup_failed", "peer_pairing_unknown", "peer_pairing_unknown_cleanup_failed", "peer_pairing_exists",
  "peer_pairing_permissions", "peer_pairing_invalid", "peer_pairing_integrity", "peer_pairing_protection",
  "peer_pairing_confirmation", "peer_pairing_changed", "peer_pairing_revoked", "peer_pairing_consumed", "peer_pairing_exhausted",
  "peer_device_reference_invalid", "peer_device_proof_invalid", "peer_device_certificate_mismatch",
  "peer_device_required", "peer_device_mismatch", "peer_device_rollback",
  "peer_transport_failed", "peer_cleanup_failed", "peer_exchange_unknown", "peer_address_invalid", "peer_name_invalid",
]);
function invalid(): never { throw new PeerError("peer_request_invalid"); }
/** Validate an already decoded object, without stringify/parse or invoking
 * accessors. Text boundaries must use parsePeerRequest for duplicate keys.
 * This creates a checked snapshot, never a grant or trusted plugin identity.
 */
export function validatePeerRequest(value: unknown): PeerRequest {
  const v = ownDataFields(value, ["peerVersion", "mode", "peerSha256", "scope", "payloadHex"]);
  if (!v) invalid();
  if (v.peerVersion !== 1 || (v.mode !== "connect" && v.mode !== "listen")
    || !hexIdentifier(v.peerSha256, 32) || !dottedIdentifier(v.scope)
    || typeof v.payloadHex !== "string" || v.payloadHex.length > MAX_PEER_BYTES * 2
    || v.payloadHex.length % 2 !== 0 || /[^0-9a-f]/.test(v.payloadHex)) invalid();
  return { peerVersion: 1, mode: v.mode, peerSha256: v.peerSha256, scope: v.scope, payloadHex: v.payloadHex };
}
export function parsePeerRequest(input: string): PeerRequest {
  let value: unknown;
  try { value = readUniqueJson(input, 65_536); }
  catch { return invalid(); }
  return validatePeerRequest(value);
}
// Current worker/Node engines provide standard native hex conversion. Keep
// the ES2022 SDK fallback for other consumers, with one shared implementation.
// Capture the intrinsic: an input's own toHex method must never be invoked.
const nativeHex = /* @__PURE__ */ (() => ({
  encode: (Uint8Array.prototype as Uint8Array & { toHex?: () => string }).toHex,
  decode: (Uint8Array as typeof Uint8Array & { fromHex?: (text: string) => Uint8Array }).fromHex,
}))();
const hexDigits = "0123456789abcdef";
let hexBytes: string[] | undefined;
function encodeHex(data: Uint8Array): string {
  if (nativeHex.encode) return nativeHex.encode.call(data);
  hexBytes ??= Array.from({ length: 256 }, (_, byte) => hexDigits[byte >>> 4]! + hexDigits[byte & 15]!);
  const parts = new Array<string>(data.length);
  for (let i = 0; i < data.length; i++) parts[i] = hexBytes[data[i]!]!;
  return parts.join("");
}
function decodeHex(text: string): Uint8Array {
  // Callers have required canonical lowercase pairs and the payload bound.
  if (nativeHex.decode) return nativeHex.decode(text);
  const bytes = new Uint8Array(text.length / 2);
  for (let i = 0; i < bytes.length; i++) {
    const high = text.charCodeAt(i * 2), low = text.charCodeAt(i * 2 + 1);
    bytes[i] = ((high <= 57 ? high - 48 : high - 87) << 4) | (low <= 57 ? low - 48 : low - 87);
  }
  return bytes;
}
/** Convert one validated wire snapshot to the binary input used by both clients. */
export function decodePeerRequest(value: unknown): PeerInput {
  const {mode, peerSha256, scope, payloadHex} = validatePeerRequest(value);
  return {mode, peerSha256, scope, data: decodeHex(payloadHex)};
}
/** Snapshot binary input into the bounded immutable wire request. Hex is an
 * encoding for this JSON boundary, not compression or permission authority.
 */
export function createPeerRequest(options: PeerInput): PeerRequest {
  const data = options.data;
  if (!(data instanceof Uint8Array) || data.length > MAX_PEER_BYTES) invalid();
  const payloadHex = encodeHex(data);
  return validatePeerRequest({ peerVersion: 1, mode: options.mode, peerSha256: options.peerSha256, scope: options.scope, payloadHex });
}
/** Accept only the original peer, mode and purpose; no remote redirect or grant. */
export function parsePeerResult(input: string, request: PeerRequest): Uint8Array {
  return decodeResult(input, validatePeerRequest(request));
}
function decodeResult(input: string, expected: PeerRequest): Uint8Array {
  const result = parsePeerRequest(input);
  if (result.mode !== expected.mode || result.peerSha256 !== expected.peerSha256 || result.scope !== expected.scope) invalid();
  return decodeHex(result.payloadHex);
}
const MAX_EXCHANGE_TIMEOUT_MS = 15_000;

export function createPeerClient(exchange: PeerExchange): PeerClient {
  return {
    async exchange(options) {
      const { signal, timeoutMs = MAX_EXCHANGE_TIMEOUT_MS } = options;
      if (!validTransferOptions(timeoutMs, MAX_EXCHANGE_TIMEOUT_MS, signal)) invalid();
      if (signal?.aborted) throw new PeerError("peer_cancelled");
      let dispatched = false;
      const transfer = new TransferDeadline(signal, timeoutMs, reason =>
        new PeerError(dispatched ? "peer_exchange_unknown" :
          reason === "aborted" ? "peer_cancelled" : "peer_deadline_exceeded"));
      try {
        transfer.listen();
        const request = Object.freeze(createPeerRequest(options));
        const response = transportReply(await transfer.exchange(signal => {
          dispatched = true;
          return exchange(request, signal);
        }).catch(() => { throw transfer.failure ?? new PeerError("peer_exchange_unknown"); }));
        transfer.check();
        if (!response) throw new PeerError("peer_exchange_unknown");
        if ("error" in response) throw new PeerError(errors.has(response.error) ? response.error : "peer_exchange_unknown");
        let bytes: Uint8Array;
        try { bytes = decodeResult(response.result, request); }
        catch { throw new PeerError("peer_exchange_unknown"); }
        try { transfer.check(); return bytes; }
        catch (error) { bytes.fill(0); throw error; }
      } finally {
        transfer.dispose();
      }
    },
  };
}

/** Binding supplied only as the second handle argument by the isolated worker.
 * The parent owns the deadline, cancellation, original plugin, consent and I/O.
 * This entry needs no browser timers, Node, process or ambient network API.
 */
export type WorkerPeerExchange = (request: string) => string;
export function createWorkerPeerClient(exchange: WorkerPeerExchange) {
  let consumed = false;
  return { async exchange(options: WorkerPeerOptions): Promise<Uint8Array> {
    if (consumed) throw new PeerError("peer_binding_consumed");
    if (options.signal !== undefined || options.timeoutMs !== undefined || typeof exchange !== "function") invalid();
    const request = Object.freeze(createPeerRequest(options));
    consumed = true;
    let result: string;
    try { result = exchange(JSON.stringify(request)); }
    catch { throw new PeerError("peer_exchange_unknown"); }
    try { return decodeResult(result, request); }
    catch { throw new PeerError("peer_exchange_unknown"); }
  } };
}
